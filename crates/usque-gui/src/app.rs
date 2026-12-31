use crate::core_proc::{run_once, CoreMsg, CoreProc, WakeTx};
use crate::helper_client::{map_helper_state, HelperClient, HelperOutcome, StartTunParams};
use crate::ota::{OtaMsg, OtaPlan, OtaPrepared};
use crate::paths;
use crate::single_instance::{InstanceCmd, InstanceGuard};
use crate::system_proxy::{ApplyOutcome, SystemProxyManager, SystemRunner};
use crate::trace_client::{
    fetch_trace_direct, fetch_trace_latency, fetch_trace_via_proxy, fetch_trace_via_proxy_retry,
    trace_direct_once, trace_via_proxy_once, trace_via_socks_once,
};
use crate::tray::{spawn_tray, TrayCmd, TrayHandle};
use crate::zt_handler;
use eframe::egui;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use usque_logic::core_args::{
    build_account_set_args, build_attempt_socks_args, build_enroll_args, build_proxy_args,
    build_register_args, build_register_jwt_args,
};
use usque_logic::tray::{
    backend_log_id, hide_plan, icon_kind, on_tray_disconnect, on_window_close, quit_may_proceed,
    restore_plan, should_tick_periodic, BackendDecision, DisconnectAction, WindowBackend,
    WindowCloseAction,
};
use usque_logic::wizard::{
    can_advance, config_looks_valid, identity_initial_phase, identity_phase_on_interrupted,
    identity_phase_on_reconcile, identity_phase_on_submit, identity_phase_on_submit_end, next_step,
    prev_step, resolve_onboarding_done, resolve_resume_step, validate_license_key, wizard_needed,
    IdentityMethod, IdentityPhase, WizardFacts, WizardStep,
};
use usque_logic::{
    apply_zt_h2_endpoints, classify_license_failure, classify_zero_trust_register_failure,
    connect_error_message, enrollment_url, format_bytes, format_rate, has_physical_default_route,
    is_handshake_failure, is_hard_stall, license_failure_key, license_notice, migrate_legacy,
    normalize_team_domain, parse_status_line, plan_attempts_for, plan_uninstall,
    profile_switch_plan, rate_between, redact_secrets, render_filtered, rx_avg_bps, session_total,
    should_zt_next_attempt, stall_duration_secs, transition, uninstall_confirmation_text,
    validate_jwt, zero_trust_failure_advice, zt_attempt_snis, zt_attempts_failure_message,
    zt_endpoint_v4_from_config, Account, AccountKind, Event, LicenseNotice, LogEntry, LogFilter,
    LogLevel, Mode, ProfileStore, ProxyBackend, ProxyType, RateHistory, Sensitivity, Settings,
    StatusKind, TraceInfo, TrafficObservation, TrafficRate, TrafficSample, Transport,
    UninstallFacts, UninstallStep, WarpStatus, Watchdog, WatchdogAction, WatchdogPhase, Winner,
    ZtEnrollmentSession, VETO_WINDOW_SECS, ZERO_TRUST_CONSOLE_COMMAND, ZERO_TRUST_SNI,
};

/// Panduan mendapatkan team token Zero Trust: field nama tim,
/// tombol "Dapatkan token" membuka halaman enrollment, lalu token
/// ditangkap otomatis lewat callback scheme sesudah login SSO
/// (F25/m8); perintah console tetap tersedia sebagai fallback.
/// Dipakai form Tambah Akun dan langkah Identitas wizard. Nama tim
/// hanya untuk tombol buka + sesi callback; register cukup JWT
/// valid. Mengembalikan host tim bila tombol "Dapatkan token"
/// ditekan pada frame ini (pemanggil memulai sesi callback +
/// mengarahkan fokus ke field JWT).
fn zero_trust_guide_ui(
    ui: &mut egui::Ui,
    team_name: &mut String,
    open_fallback: &mut Option<String>,
) -> Option<String> {
    ui.horizontal(|ui| {
        ui.label("Nama tim:");
        ui.add(
            egui::TextEdit::singleline(team_name)
                .hint_text("namatim")
                .desired_width(260.0),
        );
    });
    let host = normalize_team_domain(team_name);
    if !team_name.trim().is_empty() && host.is_none() {
        ui.colored_label(
            egui::Color32::from_rgb(200, 140, 40),
            "Nama tim belum valid. Isi nama tim saja (mis. namatim), host penuh, atau URL https://…/warp.",
        );
    }
    let url = host.as_deref().map(enrollment_url);
    let mut opened_host = None;
    ui.horizontal(|ui| {
        let open = ui.add_enabled(url.is_some(), egui::Button::new("Dapatkan token"));
        if open.clicked() {
            if let (Some(url), Some(host)) = (&url, &host) {
                opened_host = Some(host.clone());
                match std::process::Command::new("xdg-open").arg(url).spawn() {
                    Ok(_) => *open_fallback = None,
                    Err(_) => *open_fallback = Some(url.clone()),
                }
            }
        }
        if let Some(url) = &url {
            ui.label(egui::RichText::new(url).monospace().small());
        }
    });
    if let Some(fallback_url) = open_fallback.clone() {
        ui.colored_label(
            egui::Color32::from_rgb(200, 140, 40),
            "Browser tidak bisa dibuka otomatis. Buka URL ini manual:",
        );
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(&fallback_url).monospace());
            if ui.button("Salin URL").clicked() {
                ui.ctx().copy_text(fallback_url);
            }
        });
    }
    ui.label("1. Isi nama tim, klik Dapatkan token, lalu login SSO.");
    ui.label("2. Sesudah login, browser akan menawarkan membuka Usque GUI — setujui, token terisi otomatis di bawah.");
    ui.label("Bila tawaran itu tidak muncul, cara manual: jalankan perintah ini di console browser (F12 → Console) pada halaman sukses:");
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new(ZERO_TRUST_CONSOLE_COMMAND).monospace());
            if ui.button("Salin perintah").clicked() {
                ui.ctx().copy_text(ZERO_TRUST_CONSOLE_COMMAND.to_string());
            }
        });
    });
    ui.label("3. Token terisi otomatis (atau tempel hasil perintah manual), lalu segera Register.");
    ui.label("Token hanya dipakai sekali untuk register dan tidak disimpan. Token bersifat rahasia sesaat — jangan dibagikan ke siapa pun.");
    ui.label("Catatan: callback memakai scheme yang sama dengan klien WARP resmi; Usque GUI menjadi handler-nya hanya untuk sesi user ini.");
    opened_host
}

fn backend_labels(backends: &[ProxyBackend]) -> String {
    backends
        .iter()
        .map(|b| b.label_id())
        .collect::<Vec<_>>()
        .join("+")
}

#[derive(PartialEq, Clone, Copy)]
enum Screen {
    Home,
    Proxy,
    Accounts,
    Settings,
    Diagnostics,
    About,
}

pub struct UsqueApp {
    state: usque_logic::State,
    /// Settings profil aktif (salinan kerja; sumber kebenaran di
    /// `store`, disinkronkan lewat persist_active_settings).
    settings: Settings,
    /// Akun + profil (F25).
    store: ProfileStore,
    /// Profil yang sedang diedit di layar Pengaturan (draft terpisah
    /// agar connect selalu memakai profil aktif).
    edit_profile_id: Option<String>,
    edit_settings: Settings,
    edit_proxy_port_text: String,
    edit_connect_port_text: String,
    edit_mtu_text: String,
    // Form tambah akun.
    new_account_name: String,
    new_account_method: IdentityMethod,
    new_account_license: String,
    new_account_jwt: String,
    /// Domain tim Zero Trust di form tambah akun (hanya untuk tombol
    /// buka halaman enrollment; register cukup JWT).
    new_account_team_domain: String,
    new_account_import: String,
    /// Akun yang register-nya sedang berjalan (None = tidak ada).
    account_busy: Option<String>,
    /// Akun tujuan register_rx yang sedang berjalan.
    register_account_id: Option<String>,
    rename_account: Option<(String, String)>,
    rename_profile: Option<(String, String)>,
    new_profile_name: String,
    new_profile_account: Option<String>,
    delete_account_confirm: Option<String>,
    delete_profile_confirm: Option<String>,
    /// Ganti profil menunggu konfirmasi putus sesi.
    switch_pending: Option<String>,
    /// Ganti profil terkonfirmasi, menunggu state Disconnected
    /// untuk dieksekusi (temuan lapangan 11 Desember 2026: profil
    /// berubah saat masih Disconnecting dan sesi stuck).
    pending_profile_switch: Option<String>,
    /// Kapan Disconnecting dimulai (timeout 20 dtk -> query status).
    disconnect_started: Option<Instant>,
    /// Terakhir query status timeout disconnect dilakukan.
    disconnect_timeout_checked: Option<Instant>,
    /// stop_tun sudah dikirim ulang sesudah timeout disconnect.
    disconnect_resent: bool,
    /// Tombol "Paksa berhenti" tampil (helper masih sibuk sesudah
    /// stop ulang, atau tidak responsif).
    force_stop_available: bool,
    /// Paksa berhenti sedang berjalan.
    force_stop_in_flight: bool,
    /// Percobaan SNI Zero Trust sesi connect ini (model George:
    /// endpoint 197.x + SNI zt-masque lebih dulu).
    zt_attempts: Vec<String>,
    zt_attempt_idx: usize,
    /// Endpoint Zero Trust 162.159.197.x dari config akun aktif.
    zt_endpoint: Option<String>,
    /// Kombinasi ZT yang warp aktif sudah disimpan ke profil.
    zt_winner_saved: bool,
    /// Detail error connect terakhir (keputusan percobaan ZT).
    last_connect_error: Option<String>,
    /// register_rx berikutnya adalah hasil `enroll`, bukan register.
    enroll_applying: bool,
    /// Sesudah enroll sukses, lanjutkan connect yang tertunda.
    pending_connect_after_enroll: bool,
    /// Hash token callback terakhir yang dikonsumsi (dedupe callback
    /// identik berulang dalam satu sesi enrollment).
    zt_last_token_hash: Option<u64>,
    /// Team token Zero Trust di wizard (sekali pakai, tidak disimpan).
    wizard_jwt_text: String,
    /// Domain tim Zero Trust di wizard (hanya untuk tombol buka
    /// halaman enrollment; register cukup JWT).
    wizard_team_domain: String,
    /// URL enrollment yang gagal dibuka otomatis (xdg-open gagal):
    /// ditampilkan untuk dibuka manual + tombol salin.
    zt_open_fallback: Option<String>,
    /// Sesudah "Dapatkan token" ditekan: arahkan fokus ke field JWT
    /// pada frame berikutnya (token enrollment berumur singkat).
    zt_focus_jwt: bool,
    /// Pengingat "token berumur singkat" tampil sesudah Dapatkan
    /// token ditekan, sampai register dijalankan.
    zt_token_pending: bool,
    /// Register yang sedang berjalan memakai metode Zero Trust
    /// (untuk saran ambil token baru bila gagal).
    register_zt: bool,
    /// Sesi callback Zero Trust (F25/m8): tim yang ditunggu callback
    /// scheme sesudah Dapatkan token ditekan.
    zt_session: ZtEnrollmentSession,
    /// Form mana yang memulai sesi callback (token diisi ke sana).
    zt_context: ZtContext,
    /// Channel watcher file handoff token (hanya selama sesi menunggu).
    zt_watch_rx: Option<Receiver<ZtWatchMsg>>,
    zt_watch_stop: Option<Arc<AtomicBool>>,
    /// Channel log registrasi handler scheme (thread latar).
    zt_handler_rx: Option<Receiver<String>>,
    /// Token tiba dari callback: arahkan fokus ke tombol Register.
    zt_focus_register: bool,
    /// JWT saat ini berasal dari callback otomatis (label hijau).
    zt_from_callback: bool,
    /// Nama akun pertama di wizard.
    wizard_account_name: String,
    // Single-instance (F27 Bug 3): guard flock+socket + perintah
    // instance kedua ("show"/token ZT).
    instance_guard: Option<InstanceGuard>,
    instance_rx: Option<Receiver<InstanceCmd>>,
    // Versi komponen terpasang (F27 Bug 1): file VERSION dan/atau
    // status helper.
    installed_version: Option<usque_logic::Version>,
    helper_version: Option<usque_logic::Version>,
    helper_version_rx: Option<Receiver<Option<usque_logic::Version>>>,
    // Update OTA (F27).
    update_rx: Option<Receiver<OtaMsg>>,
    update_check_manual: bool,
    update_auto_checked: bool,
    update_status: Option<String>,
    update_release: Option<usque_logic::ReleaseInfo>,
    update_progress: Option<(u64, u64)>,
    update_installing: bool,
    update_installed: Option<crate::ota::OtaInstalled>,
    update_prepared: Option<OtaPrepared>,
    update_preparing: bool,
    update_auto_install: Option<bool>,
    update_pending_prepared: Option<OtaPrepared>,
    update_reconnect_watch: bool,
    update_reconnect_after: bool,
    screen: Screen,
    mode: Mode,
    core: Option<CoreProc>,
    core_rx: Option<Receiver<CoreMsg>>,
    // Sesi TUN lewat helper (M2): channel hasil worker thread, flag
    // berhenti polling, dan stage/pesan helper terakhir untuk UI.
    tun_rx: Option<Receiver<TunMsg>>,
    tun_tx: Option<WakeTx<TunMsg>>,
    tun_stop: Option<Arc<AtomicBool>>,
    helper_stage: Option<String>,
    helper_message: Option<String>,
    // Sinkronisasi status helper sekali saat GUI dibuka (daemon
    // persisten: TUN bisa sudah jalan sebelum GUI ini ada).
    startup_synced: bool,
    register_rx: Option<Receiver<Result<String, String>>>,
    trace_rx: Option<Receiver<Result<TraceInfo, String>>>,
    trace: Option<TraceInfo>,
    // Proxy sistem (F18): snapshot/backup/apply/restore SOCKS lokal.
    system_proxy: SystemProxyManager,
    diag_rx: Option<Receiver<DiagMsg>>,
    // Log berlevel (F24): entri + filter + teks render untuk TextEdit.
    log: Vec<LogEntry>,
    log_filter: LogFilter,
    diag_log_text: String,
    diag_log_dirty: bool,
    diag_autoscroll: bool,
    notice: Option<String>,
    // Pemberitahuan lisensi WARP+ (temuan m4): kuning, bisa ditutup,
    // kegagalan identik tidak dimunculkan lagi dalam sesi ini.
    license_notice: Option<LicenseNotice>,
    license_dismissed: std::collections::HashSet<String>,
    // Context egui untuk membangunkan frame dari thread pekerja.
    egui_ctx: Option<egui::Context>,
    // Indikator trafik (F23).
    traffic_start: Option<TrafficSample>,
    traffic_prev: Option<TrafficSample>,
    traffic_rate: TrafficRate,
    traffic_history: RateHistory,
    traffic_last_sample: Option<Instant>,
    traffic_started_at: Option<Instant>,
    trace_latency_ms: Option<u64>,
    trace_last_at: Option<Instant>,
    latency_rx: Option<Receiver<Result<(TraceInfo, u64), String>>>,
    // Watchdog auto-reconnect (F26): keputusan murni usque-logic,
    // probe trace di thread pekerja, eksekusi disconnect/connect
    // di GUI. Thread hanya membangunkan GUI pada kejadian berarti
    // (gagal, jaringan berubah, pulih, tick siklus reconnect) agar
    // jendela tersembunyi tidak ter-remap repaint berkala (m4).
    watchdog: Watchdog,
    watchdog_rx: Option<Receiver<WatchdogMsg>>,
    watchdog_stop: Option<Arc<AtomicBool>>,
    /// Thread watchdog beralih ke tick 1 detik selama siklus
    /// reconnect/backoff (deadline percobaan + timer backoff).
    watchdog_cycle: Arc<AtomicBool>,
    /// Indikator Beranda saat macet/reconnect berjalan.
    watchdog_status: Option<String>,
    /// Siklus reconnect watchdog sedang berjalan.
    watchdog_reconnecting: bool,
    /// Disconnect saat ini diinisiasi watchdog (bukan user):
    /// disconnect() tidak boleh membatalkan watchdog-nya sendiri.
    watchdog_disconnecting: bool,
    /// Connect percobaan reconnect dimulai (deadline verifikasi).
    watchdog_attempt_started: Option<Instant>,
    /// Backoff berakhir pada waktu ini.
    watchdog_backoff_until: Option<Instant>,
    /// Keadaan jaringan fisik terakhir yang dilaporkan thread
    /// (dedupe log perubahan).
    watchdog_physical_up: bool,
    /// Acuan waktu monoton watchdog (detik sejak GUI start) untuk
    /// cooldown sesudah auto-reconnect.
    watchdog_epoch: Instant,
    // Uninstall bersih dari GUI (F22).
    uninstall_confirm: bool,
    uninstall_delete_config: bool,
    uninstall_pending: bool,
    uninstall_rx: Option<Receiver<WizardInstallMsg>>,
    uninstall_done: Option<String>,
    /// Path artefak yang ada sebelum uninstall berjalan; dipakai
    /// ringkasan verifikasi sesudahnya.
    uninstall_before: Vec<std::path::PathBuf>,
    // Tray StatusNotifier (F19): None bila host tidak tersedia.
    tray: Option<TrayHandle>,
    // Menu tray Keluar menunggu cleanup bersih sebelum proses keluar.
    quit_pending: bool,
    quit_started: Option<Instant>,
    x11_window: Option<u32>,
    x11_focused: bool,
    // true hanya saat keluar proses memang dikehendaki (Keluar tray
    // sesudah cleanup, atau X tanpa tray).
    allow_close: bool,
    // Jendela sedang disembunyikan ke tray.
    window_hidden: bool,
    // Backend jendela terpilih sebelum run_native (X11/XWayland vs
    // Wayland native): menentukan rencana hide/restore ke tray.
    backend: WindowBackend,
    // field teks untuk settings numerik
    proxy_port_text: String,
    connect_port_text: String,
    mtu_text: String,
    // Wizard first-run (F21): menggantikan view utama sampai selesai.
    wizard_active: bool,
    wizard_step: WizardStep,
    wizard_test_skipped: bool,
    wizard_test_passed: bool,
    wizard_install_rx: Option<Receiver<WizardInstallMsg>>,
    identity_phase: IdentityPhase,
    identity_method: IdentityMethod,
    license_text: String,
    /// License key menunggu dipasang sesudah register berhasil.
    license_pending: Option<String>,
    /// register_rx berikutnya adalah hasil `account set`, bukan register.
    license_applying: bool,
}

enum WizardInstallMsg {
    Log(String),
    Done(Result<(), String>),
}

/// Form pemilik sesi callback Zero Trust.
#[derive(PartialEq, Clone, Copy)]
enum ZtContext {
    Wizard,
    Accounts,
}

/// Pesan watcher handoff token callback ke GUI.
enum ZtWatchMsg {
    Token(String),
    Expired,
}

enum DiagMsg {
    Log(String),
    Done(Option<Winner>),
}

/// Pesan thread watchdog (F26) ke GUI.
enum WatchdogMsg {
    /// Hasil satu health check yang berarti (gagal, jaringan fisik
    /// berubah, atau pulih sesudah gagal). Trace sukses rutin tidak
    /// dikirim agar GUI tersembunyi tidak dibangunkan berkala.
    Health {
        ok: bool,
        obs: TrafficObservation,
        physical_up: bool,
        latency_ms: Option<u64>,
        detail: String,
    },
    /// Tick 1 detik selama siklus reconnect/backoff.
    Tick,
}

/// Pesan dari worker thread TUN (start + polling + stop) ke GUI.
enum TunMsg {
    /// Helper masih bekerja / status polling sehat: perbarui stage.
    Progress { stage: String, message: String },
    /// Helper melaporkan TUN connected.
    Connected { stage: String, message: String },
    /// Start gagal (termasuk helper tidak ada): → Error stage helper.
    Failed { stage: String, detail: String },
    /// Stop selesai dan cleanup terkonfirmasi: → Disconnected.
    Stopped,
    /// Cleanup route/DNS gagal atau tidak terkonfirmasi.
    CleanupFailed { detail: String },
    /// Polling menemukan TUN hilang saat Connected (core mati /
    /// helper error / helper hilang): GUI tidak boleh tetap Connected.
    PollLost {
        stage: String,
        detail: String,
        helper_missing: bool,
    },
    /// Sinkronisasi startup: helper sudah TUN connected sebelum GUI
    /// dibuka (daemon persisten) — GUI mengadopsi sesi yang berjalan.
    StartupConnected { stage: String, message: String },
    /// Sinkronisasi startup: journal cleanup gagal tertinggal.
    StartupCleanupFailed { detail: String },
    /// Sinkronisasi startup: tidak ada sesi TUN berjalan.
    StartupIdle,
    /// Hasil query status sesudah timeout disconnect 20 dtk:
    /// helper masih punya sesi TUN atau tidak.
    StopTimeoutStatus {
        session_gone: bool,
        cleanup_failed: Option<String>,
        detail: String,
        /// Socket helper tidak menjawab sama sekali (timeout/
        /// protokol), bukan sekadar sibuk.
        unresponsive: bool,
    },
    /// Hasil tombol "Paksa berhenti".
    ForceStopResult { outcome: ForceStopOutcome },
}

/// Hasil paksa berhenti TUN dari GUI.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ForceStopOutcome {
    /// Helper mengonfirmasi sesi hilang (disconnected/error).
    Gone {
        detail: String,
    },
    CleanupFailed {
        detail: String,
    },
    /// Helper menjawab tetapi sesi masih berjalan/sibuk.
    Busy {
        detail: String,
    },
    /// Socket helper tidak menjawab sama sekali.
    Unresponsive {
        detail: String,
    },
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Default for UsqueApp {
    fn default() -> Self {
        Self::new_with_backend(WindowBackend::WaylandNative)
    }
}

impl UsqueApp {
    fn new_with_backend(backend: WindowBackend) -> Self {
        // F25: muat store akun+profil; migrasi layout lama
        // (config.json + settings.json) tanpa memindah file config.
        let mut store = load_or_migrate_store();
        let mut settings = store
            .active_profile()
            .map(|p| p.settings.clone())
            .unwrap_or_default();
        // Migrasi onboarding (F21): settings lama tanpa field
        // onboarding_done dianggap selesai bila sudah registered,
        // agar user existing tidak diganggu wizard.
        let registered = store
            .active_account()
            .map(|a| paths::account_config_path(a).exists())
            .unwrap_or(false);
        let field_present = std::fs::read_to_string(paths::settings_path())
            .map(|t| t.contains("\"onboarding_done\""))
            .unwrap_or(false)
            || std::fs::read_to_string(paths::profiles_path())
                .map(|t| t.contains("\"onboarding_done\""))
                .unwrap_or(false);
        let resolved = resolve_onboarding_done(field_present, settings.onboarding_done, registered);
        if resolved != settings.onboarding_done {
            settings.onboarding_done = resolved;
            if let Some(p) = store.active_profile().map(|p| p.id.clone()) {
                let _ = store.update_profile_settings(&p, settings.clone());
            }
            save_store(&store);
            save_settings(&settings);
        }
        let wizard_forced = matches!(
            std::env::var("USQUE_WIZARD").ok().as_deref(),
            Some("1") | Some("true") | Some("yes")
        );
        let wizard_active = wizard_needed(settings.onboarding_done, registered, wizard_forced);
        // Resume persisten dengan gerbang keras ditegakkan ulang
        // (Ketentuan/Identitas) oleh resolve_resume_step.
        let identity_ready = store
            .active_account()
            .and_then(|a| std::fs::read_to_string(paths::account_config_path(a)).ok())
            .map(|t| config_looks_valid(&t))
            .unwrap_or(false);
        let resume_facts = WizardFacts {
            registered,
            identity_ready,
            mode: Mode::Proxy,
            helper_available: crate::helper_client::default_socket_path().exists(),
            terms_accepted: settings.terms_accepted,
            settings_valid: settings.validate().is_ok(),
            test_passed: false,
            test_skipped: false,
        };
        let wizard_step = resolve_resume_step(settings.wizard_step, &resume_facts);
        let watchdog_sensitivity = store.auto_reconnect_sensitivity;
        let identity_phase = identity_initial_phase(&resume_facts);
        let mut app = UsqueApp {
            state: usque_logic::State::Disconnected,
            proxy_port_text: settings.proxy_port.to_string(),
            connect_port_text: settings.connect_port.to_string(),
            mtu_text: settings.mtu.to_string(),
            edit_proxy_port_text: settings.proxy_port.to_string(),
            edit_connect_port_text: settings.connect_port.to_string(),
            edit_mtu_text: settings.mtu.to_string(),
            edit_settings: settings.clone(),
            edit_profile_id: store.active_profile().map(|p| p.id.clone()),
            new_account_name: String::new(),
            new_account_method: IdentityMethod::Free,
            new_account_license: String::new(),
            new_account_jwt: String::new(),
            new_account_team_domain: String::new(),
            new_account_import: String::new(),
            account_busy: None,
            register_account_id: None,
            rename_account: None,
            rename_profile: None,
            new_profile_name: String::new(),
            new_profile_account: None,
            delete_account_confirm: None,
            delete_profile_confirm: None,
            switch_pending: None,
            pending_profile_switch: None,
            disconnect_started: None,
            disconnect_timeout_checked: None,
            disconnect_resent: false,
            force_stop_available: false,
            force_stop_in_flight: false,
            zt_attempts: Vec::new(),
            zt_attempt_idx: 0,
            zt_endpoint: None,
            zt_winner_saved: false,
            last_connect_error: None,
            enroll_applying: false,
            pending_connect_after_enroll: false,
            instance_guard: None,
            instance_rx: None,
            installed_version: read_installed_version_file(),
            helper_version: None,
            helper_version_rx: spawn_helper_version_query(),
            update_rx: None,
            update_check_manual: false,
            update_auto_checked: false,
            update_status: None,
            update_release: None,
            update_progress: None,
            update_installing: false,
            update_installed: None,
            update_prepared: None,
            update_preparing: false,
            update_auto_install: None,
            update_pending_prepared: None,
            update_reconnect_watch: false,
            update_reconnect_after: false,
            zt_last_token_hash: None,
            wizard_jwt_text: String::new(),
            wizard_team_domain: String::new(),
            zt_open_fallback: None,
            zt_focus_jwt: false,
            zt_token_pending: false,
            register_zt: false,
            zt_session: ZtEnrollmentSession::new(),
            zt_context: ZtContext::Accounts,
            zt_watch_rx: None,
            zt_watch_stop: None,
            zt_handler_rx: None,
            zt_focus_register: false,
            zt_from_callback: false,
            wizard_account_name: "Akun utama".to_string(),
            store,
            settings,
            screen: Screen::Home,
            mode: Mode::Proxy,
            core: None,
            core_rx: None,
            tun_rx: None,
            tun_tx: None,
            tun_stop: None,
            helper_stage: None,
            helper_message: None,
            startup_synced: false,
            register_rx: None,
            trace_rx: None,
            trace: None,
            system_proxy: SystemProxyManager::new(
                Box::new(SystemRunner),
                paths::system_proxy_backup_path(),
            ),
            diag_rx: None,
            log: Vec::new(),
            log_filter: LogFilter::for_build(cfg!(debug_assertions)),
            diag_log_text: String::new(),
            diag_log_dirty: true,
            diag_autoscroll: true,
            notice: None,
            license_notice: None,
            license_dismissed: std::collections::HashSet::new(),
            egui_ctx: None,
            traffic_start: None,
            traffic_prev: None,
            traffic_rate: TrafficRate {
                down_bps: 0.0,
                up_bps: 0.0,
            },
            traffic_history: RateHistory::new(60),
            traffic_last_sample: None,
            traffic_started_at: None,
            trace_latency_ms: None,
            trace_last_at: None,
            latency_rx: None,
            watchdog: Watchdog::with_sensitivity(watchdog_sensitivity),
            watchdog_rx: None,
            watchdog_stop: None,
            watchdog_cycle: Arc::new(AtomicBool::new(false)),
            watchdog_status: None,
            watchdog_reconnecting: false,
            watchdog_disconnecting: false,
            watchdog_attempt_started: None,
            watchdog_backoff_until: None,
            watchdog_physical_up: true,
            watchdog_epoch: Instant::now(),
            uninstall_confirm: false,
            uninstall_delete_config: false,
            uninstall_pending: false,
            uninstall_rx: None,
            uninstall_done: None,
            uninstall_before: Vec::new(),
            tray: None,
            quit_pending: false,
            quit_started: None,
            x11_window: None,
            x11_focused: false,
            allow_close: false,
            window_hidden: false,
            backend,
            wizard_active,
            wizard_step,
            wizard_test_skipped: false,
            wizard_test_passed: false,
            wizard_install_rx: None,
            identity_phase,
            identity_method: IdentityMethod::Free,
            license_text: String::new(),
            license_pending: None,
            license_applying: false,
        };
        match spawn_tray() {
            Ok(t) => {
                app.tray = Some(t);
                app.push_log(
                    "tray aktif: X menyembunyikan jendela ke tray; Keluar di tray memutus + membersihkan"
                        .into(),
                );
            }
            Err(e) => {
                app.push_log(format!(
                    "tray tidak tersedia ({e}); X menutup proses, daemon helper tetap persisten"
                ));
            }
        }
        app
    }
}

impl UsqueApp {
    /// GUI dengan backend jendela hasil pemilihan di main() sebelum
    /// run_native; keputusan + konsekuensinya dicatat di log startup.
    /// GUI yang dibuka handler callback saat GUI belum berjalan:
    /// token Zero Trust terisi di form yang relevan (wizard bila
    /// aktif, selain itu layar Akun & Profil).
    pub fn with_backend_zt(
        decision: BackendDecision,
        zt_callback: Option<(String, String)>,
        instance_guard: Option<InstanceGuard>,
        instance_rx: Option<Receiver<InstanceCmd>>,
    ) -> Self {
        let mut app = Self::new_with_backend(decision.backend);
        app.instance_guard = instance_guard;
        app.instance_rx = instance_rx;
        app.push_log_debug(backend_log_id(&decision).into());
        zt_handler::write_gui_lock();
        if let Some((host, token)) = zt_callback {
            app.apply_zt_callback_initial(host, token);
        }
        app
    }

    /// Isi token callback Zero Trust ke form yang relevan (wizard
    /// bila aktif, selain itu layar Akun & Profil). Dipakai start
    /// handler maupun token yang diteruskan instance kedua.
    fn apply_zt_callback_initial(&mut self, host: String, token: String) {
        let len = token.chars().count();
        if self.wizard_active {
            self.identity_method = IdentityMethod::ZeroTrust;
            self.wizard_team_domain = host;
            self.wizard_jwt_text = token;
            self.zt_context = ZtContext::Wizard;
        } else {
            self.screen = Screen::Accounts;
            self.new_account_method = IdentityMethod::ZeroTrust;
            self.new_account_team_domain = host;
            self.new_account_jwt = token;
            self.zt_context = ZtContext::Accounts;
        }
        self.zt_from_callback = true;
        self.zt_focus_register = true;
        self.notice = Some("Token diterima dari callback — klik Register".into());
        self.push_log(format!("token callback diterima ({len} karakter)"));
        zt_handler::clear_zt_files();
    }
}

/// Versi komponen terpasang dari file VERSION yang ditulis skrip
/// install (F27 Bug 1). Instalasi lama belum punya file ini.
fn read_installed_version_file() -> Option<usque_logic::Version> {
    let text = std::fs::read_to_string("/usr/lib/usque-gui/VERSION").ok()?;
    usque_logic::Version::parse(&text)
}

/// Tanya versi helper terpasang lewat status socket (thread latar,
/// hanya bila socket ada). Helper lama tidak mengirim versi.
fn spawn_helper_version_query() -> Option<Receiver<Option<usque_logic::Version>>> {
    if !crate::helper_client::default_socket_path().exists() {
        return None;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let version = crate::helper_client::HelperClient::from_env()
            .status()
            .ok()
            .and_then(|r| usque_logic::Version::parse(&r.version));
        let _ = tx.send(version);
    });
    Some(rx)
}

fn load_settings() -> Settings {
    let path = paths::settings_path();
    if let Ok(text) = std::fs::read_to_string(&path) {
        if let Ok(s) = serde_json::from_str::<Settings>(&text) {
            return s;
        }
    }
    Settings::default()
}

fn save_settings(settings: &Settings) {
    let dir = paths::config_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(text) = serde_json::to_string_pretty(settings) {
        let _ = std::fs::write(paths::settings_path(), text);
    }
}

/// Muat profiles.json; bila belum ada, migrasi dari layout lama
/// (settings.json + config.json) lalu simpan hasil migrasi.
fn load_or_migrate_store() -> ProfileStore {
    if let Ok(text) = std::fs::read_to_string(paths::profiles_path()) {
        if let Ok(store) = serde_json::from_str::<ProfileStore>(&text) {
            return store;
        }
    }
    let legacy_settings = if paths::settings_path().exists() {
        Some(load_settings())
    } else {
        None
    };
    let legacy_config = paths::warp_config_path().exists();
    let store = migrate_legacy(legacy_settings, legacy_config, now_unix());
    if !store.accounts.is_empty() {
        save_store(&store);
    }
    store
}

fn save_store(store: &ProfileStore) {
    let dir = paths::config_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(text) = serde_json::to_string_pretty(store) {
        let _ = std::fs::write(paths::profiles_path(), text);
    }
}

impl UsqueApp {
    fn push_log(&mut self, line: String) {
        self.push_log_level(LogLevel::Info, line);
    }

    fn push_log_level(&mut self, level: LogLevel, line: String) {
        self.log.push(LogEntry {
            level,
            text: redact_secrets(&line),
        });
        if self.log.len() > 1000 {
            self.log.drain(..200);
        }
        self.diag_log_dirty = true;
    }

    fn push_log_debug(&mut self, line: String) {
        self.push_log_level(LogLevel::Debug, line);
    }

    fn push_log_warn(&mut self, line: String) {
        self.push_log_level(LogLevel::Warning, line);
    }

    fn push_log_error(&mut self, line: String) {
        self.push_log_level(LogLevel::Error, line);
    }

    /// Clone context egui untuk thread pekerja (None sebelum frame
    /// pertama; spawn hanya terjadi sesudahnya).
    fn wake_ctx(&self) -> Option<egui::Context> {
        self.egui_ctx.clone()
    }

    /// Mulai sesi callback Zero Trust (F25/m8): catat tim yang
    /// ditunggu di zt-pending.json, daftarkan handler scheme
    /// (best-effort, thread latar), dan jalankan watcher handoff
    /// token. Dipanggil saat tombol Dapatkan token ditekan.
    fn begin_zt_session(&mut self, host: &str, context: ZtContext) {
        self.cancel_zt_session();
        self.zt_session.begin(host);
        self.zt_context = context;
        self.zt_from_callback = false;
        match zt_handler::write_pending(host) {
            Ok(()) => self.push_log_debug(format!(
                "sesi callback Zero Trust menunggu tim {host} (maks 10 menit)"
            )),
            Err(e) => self.push_log_warn(format!(
                "gagal menulis state sesi callback ({e}); token otomatis tidak tersedia, pakai cara manual"
            )),
        }
        // Registrasi handler scheme di thread latar (xdg-mime cepat,
        // tetapi tidak boleh menahan frame).
        let (htx, hrx) = std::sync::mpsc::channel::<String>();
        let htx = WakeTx::new(htx, self.wake_ctx());
        std::thread::spawn(move || {
            for line in zt_handler::ensure_scheme_handler() {
                htx.send(line);
            }
        });
        self.zt_handler_rx = Some(hrx);
        // Watcher handoff: polling file token tiap 300 ms hanya
        // selama sesi menunggu (maks TTL sesi).
        let (tx, rx) = std::sync::mpsc::channel::<ZtWatchMsg>();
        let tx = WakeTx::new(tx, self.wake_ctx());
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        std::thread::spawn(move || zt_watch_worker(tx, stop_thread));
        self.zt_watch_rx = Some(rx);
        self.zt_watch_stop = Some(stop);
    }

    /// Batalkan sesi callback: hentikan watcher + bersihkan file
    /// state/token.
    fn cancel_zt_session(&mut self) {
        if let Some(stop) = self.zt_watch_stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        self.zt_watch_rx = None;
        self.zt_session.cancel();
        zt_handler::clear_zt_files();
    }

    /// Token callback tiba: isi field JWT form pemilik sesi,
    /// tampilkan jendela, fokuskan Register. Token tidak pernah
    /// masuk log (hanya panjangnya).
    fn apply_zt_token(&mut self, ctx: &egui::Context, token: String) {
        // Dedupe: callback identik berulang (browser/handler bisa
        // memicu berkali-kali) hanya dikonsumsi sekali per sesi.
        let hash = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            token.hash(&mut h);
            h.finish()
        };
        if self.zt_last_token_hash == Some(hash) {
            self.push_log_debug("token callback duplikat diabaikan".into());
            return;
        }
        self.zt_last_token_hash = Some(hash);
        let len = token.chars().count();
        match self.zt_context {
            ZtContext::Wizard => {
                self.wizard_jwt_text = token;
                if let Some(host) = self.zt_session.expected_host() {
                    self.wizard_team_domain = host.to_string();
                }
            }
            ZtContext::Accounts => {
                self.new_account_jwt = token;
                self.new_account_method = IdentityMethod::ZeroTrust;
                if let Some(host) = self.zt_session.expected_host() {
                    self.new_account_team_domain = host.to_string();
                }
                self.screen = Screen::Accounts;
            }
        }
        self.zt_session.cancel();
        self.zt_token_pending = false;
        self.zt_from_callback = true;
        self.zt_focus_register = true;
        self.notice = Some("Token diterima otomatis — klik Register".into());
        self.push_log(format!("token callback diterima ({len} karakter)"));
        self.show_window(ctx);
    }

    /// Polling channel sesi callback (watcher token + log handler).
    fn poll_zt(&mut self, ctx: &egui::Context) {
        let mut handler_logs = Vec::new();
        if let Some(rx) = &self.zt_handler_rx {
            while let Ok(line) = rx.try_recv() {
                handler_logs.push(line);
            }
        }
        for line in handler_logs {
            self.push_log_debug(line);
        }
        let mut msgs = Vec::new();
        if let Some(rx) = &self.zt_watch_rx {
            while let Ok(msg) = rx.try_recv() {
                msgs.push(msg);
            }
        }
        for msg in msgs {
            match msg {
                ZtWatchMsg::Token(token) => {
                    if let Some(stop) = self.zt_watch_stop.take() {
                        stop.store(true, Ordering::Relaxed);
                    }
                    self.zt_watch_rx = None;
                    zt_handler::clear_zt_files();
                    self.apply_zt_token(ctx, token);
                }
                ZtWatchMsg::Expired => {
                    self.zt_watch_rx = None;
                    self.zt_watch_stop = None;
                    self.zt_session.cancel();
                    self.zt_token_pending = false;
                    zt_handler::clear_zt_files();
                    self.push_log(
                        "sesi callback Zero Trust kedaluwarsa (10 menit); klik Dapatkan token lagi bila masih perlu"
                            .into(),
                    );
                }
            }
        }
    }

    /// Catat durasi dari klik Stop & Keluar sampai perintah Close
    /// dikirim, agar kelambatan exit bisa diukur dari log.
    fn log_quit_elapsed(&mut self, how: &str) {
        if let Some(started) = self.quit_started.take() {
            let ms = started.elapsed().as_millis();
            self.push_log(format!(
                "keluar {how}: Close dikirim {ms} ms sesudah klik tray"
            ));
        }
    }

    fn apply(&mut self, event: Event) {
        match transition(&self.state, &event) {
            Ok(next) => {
                // Kegagalan masuk log level Error (F24).
                match &next {
                    usque_logic::State::Error { detail, .. } => {
                        self.push_log_error(format!("error: {detail}"));
                    }
                    usque_logic::State::CleanupFailed { detail } => {
                        self.push_log_error(format!("cleanup gagal: {detail}"));
                    }
                    _ => {}
                }
                self.state = next;
                if self.state == usque_logic::State::Disconnected {
                    self.disconnect_started = None;
                    self.disconnect_timeout_checked = None;
                    if let Some(id) = self.pending_profile_switch.take() {
                        self.apply_profile_switch(&id);
                        self.notice = Some(
                            "Profil berganti sesudah sesi terputus. Tekan Hubungkan untuk memakai profil ini."
                                .into(),
                        );
                    }
                }
            }
            Err(e) => self.push_log_warn(format!("transisi ditolak: {e}")),
        }
    }

    /// Proxy sistem (F18) hanya boleh menunjuk SOCKS lokal selama
    /// sesi Proxy benar-benar terhubung.
    fn system_proxy_should_apply(&self) -> bool {
        self.settings.system_proxy
            && matches!(
                self.state,
                usque_logic::State::Connected {
                    mode: Mode::Proxy,
                    ..
                }
            )
    }

    /// Rekonsiliasi proxy sistem dengan state+checkbox saat ini.
    /// Dipanggil sesudah transisi connect/disconnect/error, toggle
    /// checkbox, simpan port, dan startup (stale-restore). Apply
    /// hanya saat Connected{Proxy}+tercek; selain itu restore bila
    /// masih terpasang/ada backup.
    fn sync_system_proxy(&mut self) {
        if self.system_proxy_should_apply() {
            match self
                .system_proxy
                .apply(self.settings.proxy_type, self.settings.proxy_port)
            {
                Ok(ApplyOutcome::Applied {
                    backends,
                    proxy_type,
                    port,
                }) => {
                    self.push_log(format!(
                        "proxy sistem diterapkan ({}) ke {} 127.0.0.1:{port}",
                        backend_labels(&backends),
                        proxy_type.label_id()
                    ));
                }
                Ok(ApplyOutcome::Reapplied {
                    backends,
                    proxy_type,
                    port,
                }) => {
                    self.push_log(format!(
                        "proxy sistem diperbarui ({}) ke {} 127.0.0.1:{port}",
                        backend_labels(&backends),
                        proxy_type.label_id()
                    ));
                }
                Ok(ApplyOutcome::AlreadyApplied) => {}
                Err(e) => {
                    self.notice = Some(format!("Proxy sistem gagal diterapkan: {e}"));
                }
            }
        } else if self.system_proxy.is_applied() || self.system_proxy.has_backup() {
            match self.system_proxy.restore() {
                Ok(true) => {
                    self.push_log("proxy sistem dipulihkan ke pengaturan semula".into());
                }
                Ok(false) => {}
                Err(e) => {
                    self.notice = Some(e);
                }
            }
        }
    }

    fn registered(&self) -> bool {
        self.store
            .active_account()
            .map(|a| paths::account_config_path(a).exists())
            .unwrap_or(false)
    }

    /// Config core akun profil aktif; fallback path lama bila store
    /// kosong (wizard belum membuat akun).
    fn active_config_path(&self) -> std::path::PathBuf {
        self.store
            .active_account()
            .map(paths::account_config_path)
            .unwrap_or_else(paths::warp_config_path)
    }

    fn account_config_valid(&self, account: &Account) -> bool {
        // Akun Zero Trust belum enrolled = belum valid: config ada
        // tetapi device key belum terdaftar, handshake akan ditolak.
        if account.needs_enrollment() {
            return false;
        }
        std::fs::read_to_string(paths::account_config_path(account))
            .map(|t| config_looks_valid(&t))
            .unwrap_or(false)
    }

    /// Config file ada + isinya valid (tanpa syarat enrollment):
    /// menentukan tombol "Perbarui enrollment" bisa dijalankan.
    fn account_config_file_valid(&self, account: &Account) -> bool {
        std::fs::read_to_string(paths::account_config_path(account))
            .map(|t| config_looks_valid(&t))
            .unwrap_or(false)
    }

    /// Jalankan core `enroll` untuk akun (device key ZT). Hasil
    /// masuk lewat register_rx dengan enroll_applying=true.
    fn start_enroll(&mut self, account_id: &str) {
        if self.register_rx.is_some() {
            return;
        }
        let Some(account) = self.store.account(account_id).cloned() else {
            return;
        };
        let config_path = paths::account_config_path(&account);
        self.enroll_applying = true;
        self.account_busy = Some(account_id.to_string());
        self.register_account_id = Some(account_id.to_string());
        self.register_rx = Some(run_once(
            paths::core_binary(),
            config_path,
            build_enroll_args(&account.name),
            self.wake_ctx(),
        ));
        self.push_log(format!(
            "enroll: mendaftarkan device key akun {}…",
            account.name
        ));
    }

    /// Simpan settings kerja ke profil aktif + profiles.json +
    /// cermin settings.json (kompatibilitas rollback).
    fn persist_active_settings(&mut self) {
        if let Some(id) = self.store.active_profile().map(|p| p.id.clone()) {
            let _ = self
                .store
                .update_profile_settings(&id, self.settings.clone());
        }
        save_store(&self.store);
        save_settings(&self.settings);
    }

    fn persist_store(&mut self) {
        save_store(&self.store);
    }

    fn session_active(&self) -> bool {
        matches!(
            self.state,
            usque_logic::State::Connecting { .. }
                | usque_logic::State::Connected { .. }
                | usque_logic::State::Disconnecting
                | usque_logic::State::CleanupFailed { .. }
        ) || self.core.is_some()
            || self.tun_session_active()
    }

    /// Minta ganti profil: langsung bila terputus; saat sesi aktif
    /// tampilkan konfirmasi putus (switch_pending).
    fn request_profile_switch(&mut self, profile_id: &str) {
        if self.store.active_profile().map(|p| p.id.as_str()) == Some(profile_id) {
            return;
        }
        if matches!(self.state, usque_logic::State::Disconnecting) {
            // Sudah dalam proses putus: profil terbaru yang menang,
            // dieksekusi saat Disconnected. Jangan kirim stop lagi.
            self.pending_profile_switch = Some(profile_id.to_string());
            self.push_log_debug("ganti profil menunggu sesi terputus (Disconnecting)".into());
            return;
        }
        match profile_switch_plan(self.session_active()) {
            usque_logic::ProfileSwitchPlan::ApplyNow => self.apply_profile_switch(profile_id),
            usque_logic::ProfileSwitchPlan::ConfirmDisconnect => {
                self.switch_pending = Some(profile_id.to_string());
            }
        }
    }

    /// Terapkan profil aktif baru: settings kerja diganti settings
    /// profil itu; sesi lama (bila ada) diputus dulu oleh pemanggil
    /// konfirmasi.
    fn apply_profile_switch(&mut self, profile_id: &str) {
        // Ganti profil membatalkan siklus auto-reconnect profil lama.
        self.cancel_watchdog();
        // Simpan settings profil lama sebelum beralih.
        self.persist_active_settings();
        if let Err(e) = self.store.set_active(profile_id) {
            self.notice = Some(e);
            return;
        }
        if let Some(p) = self.store.active_profile().cloned() {
            self.settings = p.settings.clone();
            self.proxy_port_text = self.settings.proxy_port.to_string();
            self.connect_port_text = self.settings.connect_port.to_string();
            self.mtu_text = self.settings.mtu.to_string();
            self.trace = None;
            self.push_log(format!(
                "profil aktif: {} (akun {})",
                p.name,
                self.store
                    .active_account()
                    .map(|a| a.name.as_str())
                    .unwrap_or("?")
            ));
        }
        self.persist_store();
        self.sync_tray_profiles();
    }

    /// Pastikan ada akun + profil (wizard dari-nol / tombol Register
    /// Beranda). Mengembalikan id akun aktif.
    fn ensure_default_account_profile(&mut self) -> Option<String> {
        if self.store.accounts.is_empty() {
            let name = if self.wizard_account_name.trim().is_empty() {
                "Akun utama".to_string()
            } else {
                self.wizard_account_name.trim().to_string()
            };
            match self.store.add_account(&name, AccountKind::Warp, now_unix()) {
                Ok(acc) => {
                    let _ = self
                        .store
                        .add_profile("Profil utama", &acc.id, self.settings.clone());
                }
                Err(e) => {
                    self.notice = Some(e);
                    return None;
                }
            }
            self.persist_store();
        }
        self.store.active_account().map(|a| a.id.clone())
    }

    /// Register core ke config akun tertentu (F25). Secret (license/
    /// JWT) hanya hidup di argumen proses sekali jalan.
    fn start_account_register(
        &mut self,
        account_id: &str,
        method: IdentityMethod,
        secret: Option<String>,
    ) {
        // Satu register per operasi: panggilan kedua selagi register
        // berjalan (klik ganda / wizard + tombol) diabaikan agar
        // tidak ada core register ganda dan log ganda.
        if self.account_busy.is_some() {
            self.push_log_debug(
                "register: operasi akun lain masih berjalan; panggilan register diabaikan".into(),
            );
            return;
        }
        let Some(account) = self.store.account(account_id).cloned() else {
            self.notice = Some("Akun tidak ditemukan.".into());
            return;
        };
        let config_path = paths::account_config_path(&account);
        if let Some(parent) = config_path.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                self.notice = Some(format!("Gagal membuat folder akun: {e}"));
                return;
            }
            set_dir_permissions(parent);
        }
        let (args, kind) = match method {
            IdentityMethod::Free => (build_register_args(), AccountKind::Warp),
            IdentityMethod::License => {
                self.license_pending = secret.clone();
                (build_register_args(), AccountKind::WarpPlus)
            }
            IdentityMethod::ZeroTrust => (
                build_register_jwt_args(secret.as_deref().unwrap_or("")),
                AccountKind::ZeroTrust,
            ),
        };
        if let Some(acc) = self.store.accounts.iter_mut().find(|a| a.id == account_id) {
            acc.kind = kind;
            if kind == AccountKind::ZeroTrust {
                // Register ulang ZT: device key lama tidak lagi
                // berlaku untuk akun baru sampai enroll ulang.
                acc.enrolled = false;
            }
        }
        self.persist_store();
        self.register_zt = method == IdentityMethod::ZeroTrust;
        self.zt_token_pending = false;
        self.zt_from_callback = false;
        self.cancel_zt_session();
        self.account_busy = Some(account_id.to_string());
        self.register_account_id = Some(account_id.to_string());
        // Register adalah operasi akun, bukan sesi: tidak menyentuh
        // state machine sesi (temuan lapangan 11 Desember 2026:
        // Connected + StartRegister ditolak). Status berjalan
        // dibaca dari register_rx/account_busy.
        self.register_rx = Some(run_once(
            paths::core_binary(),
            config_path,
            args,
            self.wake_ctx(),
        ));
        self.push_log(format!(
            "register: menjalankan core register untuk akun {}…",
            account.name
        ));
    }

    // --- Wizard first-run (F21) ---

    fn wizard_facts(&mut self) -> WizardFacts {
        self.sync_numeric_settings();
        WizardFacts {
            registered: self.registered(),
            identity_ready: self.identity_ready(),
            mode: self.mode,
            helper_available: crate::helper_client::default_socket_path().exists(),
            terms_accepted: self.settings.terms_accepted,
            settings_valid: self.settings.validate().is_ok(),
            test_passed: self.wizard_test_passed,
            test_skipped: self.wizard_test_skipped,
        }
    }

    /// Akun aktif tersimpan valid? (config ada + field identitas lengkap)
    fn identity_ready(&self) -> bool {
        self.store
            .active_account()
            .map(|a| self.account_config_valid(a))
            .unwrap_or(false)
    }

    /// Pindah langkah wizard + simpan persisten (resume saat GUI
    /// dibuka lagi di tengah wizard).
    fn wizard_goto(&mut self, step: WizardStep) {
        self.wizard_step = step;
        self.settings.wizard_step = step;
        self.persist_active_settings();
    }

    /// Periksa hasil register: config valid → Ready, selain itu
    /// Failed. Dipakai sesudah submit berakhir dan tombol
    /// "Periksa hasil" pada fase Interrupted.
    fn wizard_reconcile_identity(&mut self) {
        self.identity_phase = identity_phase_on_reconcile(self.identity_ready());
        if self.identity_phase == IdentityPhase::Ready {
            self.push_log("wizard: akun WARP valid terdeteksi".into());
        } else {
            self.push_log("wizard: config WARP belum valid/tidak ditemukan".into());
        }
    }

    /// Mulai register dari wizard: buat akun + profil pertama bila
    /// store kosong, lalu register ke config akun aktif (F25).
    /// Zero Trust adalah jalur nyata: register --jwt.
    fn wizard_start_identity(&mut self) {
        let Some(account_id) = self.ensure_default_account_profile() else {
            return;
        };
        match self.identity_method {
            IdentityMethod::Free => {
                self.license_pending = None;
                self.identity_phase = identity_phase_on_submit();
                self.start_account_register(&account_id, IdentityMethod::Free, None);
            }
            IdentityMethod::License => match validate_license_key(&self.license_text) {
                Ok(()) => {
                    self.identity_phase = identity_phase_on_submit();
                    let key = self.license_text.trim().to_string();
                    self.start_account_register(&account_id, IdentityMethod::License, Some(key));
                }
                Err(e) => self.notice = Some(e),
            },
            IdentityMethod::ZeroTrust => match validate_jwt(&self.wizard_jwt_text) {
                Ok(()) => {
                    self.license_pending = None;
                    self.identity_phase = identity_phase_on_submit();
                    let jwt = self.wizard_jwt_text.trim().to_string();
                    self.wizard_jwt_text.clear();
                    self.start_account_register(&account_id, IdentityMethod::ZeroTrust, Some(jwt));
                }
                Err(e) => self.notice = Some(e),
            },
        }
    }

    fn wizard_finish(&mut self) {
        self.settings.onboarding_done = true;
        self.persist_active_settings();
        self.wizard_active = false;
        self.wizard_step = WizardStep::Done;
        self.push_log("wizard selesai; selamat memakai Usque".into());
    }

    fn wizard_skip_all(&mut self) {
        self.push_log("wizard dilewati user".into());
        self.wizard_finish();
    }

    /// Jalankan wizard lagi dari awal (tombol Pengaturan dan layar
    /// selesai uninstall): reset onboarding, akun/profil/config
    /// dipertahankan. Sesi aktif harus diputus dulu agar langkah
    /// Tes wizard tidak bertabrakan dengan koneksi berjalan.
    fn rerun_wizard(&mut self) {
        if matches!(
            self.state,
            usque_logic::State::Connected { .. }
                | usque_logic::State::Connecting { .. }
                | usque_logic::State::Disconnecting
        ) {
            self.notice = Some("Putuskan koneksi dulu sebelum menjalankan wizard lagi.".into());
            return;
        }
        self.cancel_watchdog();
        self.settings.reset_onboarding();
        self.persist_active_settings();
        self.wizard_active = true;
        self.wizard_step = WizardStep::Intro;
        self.wizard_test_passed = false;
        self.wizard_test_skipped = false;
        self.identity_phase = IdentityPhase::Idle;
        self.uninstall_done = None;
        self.push_log("wizard dijalankan lagi atas permintaan user".into());
    }

    /// Cari skrip install + folder artifact untuk tombol install.
    /// Keduanya opsional terpisah: skrip hilang ditutup sematan
    /// binary (F27 Bug 2), artifact helper/core tetap wajib ada.
    fn wizard_install_paths() -> (Option<std::path::PathBuf>, Option<std::path::PathBuf>) {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|p| p.to_path_buf()));
        let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        let exists = |p: &std::path::Path| p.exists();
        let script = usque_logic::pick_existing(
            usque_logic::script_candidates(exe_dir.as_deref(), &cwd, "install-helper-dev.sh"),
            &exists,
        );
        let dist = usque_logic::pick_artifact_dir(
            usque_logic::artifact_candidates(exe_dir.as_deref(), &cwd),
            &exists,
        );
        (script, dist)
    }

    /// Apakah komponen helper terpasang di sistem (socket hidup
    /// atau binary helper terpasang ada).
    fn helper_installed() -> bool {
        crate::helper_client::default_socket_path().exists()
            || std::path::Path::new("/usr/lib/usque-gui/usque-helper").exists()
    }

    /// Keputusan beda versi paket berjalan vs komponen terpasang
    /// (F27 Bug 1).
    fn installed_version_decision(&self) -> usque_logic::InstalledVersionDecision {
        let running = usque_logic::Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or(
            usque_logic::Version {
                major: 0,
                minor: 0,
                patch: 0,
            },
        );
        let exe = std::env::current_exe().unwrap_or_default();
        let exe_canon = std::fs::canonicalize(&exe).unwrap_or(exe);
        let exe_s = exe_canon.to_string_lossy();
        let running_is_installed_gui = exe_s.starts_with("/usr/lib/usque-gui/")
            || exe_s.starts_with("/usr/bin/")
            || exe_s.starts_with("/usr/local/bin/");
        usque_logic::installed_version_decision(
            running,
            self.installed_version.or(self.helper_version),
            Self::helper_installed(),
            running_is_installed_gui,
        )
    }

    fn wizard_install_helper(&mut self) {
        if self.wizard_install_rx.is_some() {
            return;
        }
        let (script, dist) = Self::wizard_install_paths();
        let Some(dist) = dist else {
            self.notice = Some(
                "Binary helper/core tidak ditemukan di dekat GUI ini, jadi TUN belum bisa                  dipasang dari sini. Jalankan paket AppImage/zip resmi Usque GUI, lalu                  pasang helper dari wizard/Beranda (password sekali)."
                    .into(),
            );
            return;
        };
        let gui_exe = match std::env::current_exe() {
            Ok(e) => e,
            Err(e) => {
                self.notice = Some(format!("path exe GUI tidak diketahui: {e}"));
                return;
            }
        };
        let (tx, rx) = std::sync::mpsc::channel::<WizardInstallMsg>();
        let tx = WakeTx::new(tx, self.wake_ctx());
        self.wizard_install_rx = Some(rx);
        self.push_log(format!(
            "install helper via pkexec (skrip: {}, artifact: {})",
            script
                .as_deref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "sematan binary".to_string()),
            dist.display()
        ));
        std::thread::spawn(move || {
            // Stage payload ke direktori reguler di luar mount
            // AppImage: mount FUSE privat user, root pkexec tidak
            // bisa membaca skrip di /tmp/.mount* (exit 126).
            // Dua lapis: paket di disk, lalu sematan binary.
            let staging = match crate::install_staging::stage_install_payload_auto(
                script.as_deref(),
                Some(&dist),
                &gui_exe,
                env!("CARGO_PKG_VERSION"),
            ) {
                Ok((root, source)) => {
                    tx.send(WizardInstallMsg::Log(format!(
                        "payload install di-stage ke {} (sumber: {source})",
                        root.display()
                    )));
                    root
                }
                Err(e) => {
                    tx.send(WizardInstallMsg::Done(Err(format!(
                        "staging payload install gagal: {e}"
                    ))));
                    return;
                }
            };
            let staged_script = staging.join("scripts/install-helper-dev.sh");
            let staged_dist = staging.join("dist");
            let out = std::process::Command::new("pkexec")
                .arg("bash")
                .arg(&staged_script)
                .arg("--yes")
                .arg(&staged_dist)
                .output();
            crate::install_staging::cleanup_staging(&staging);
            match out {
                Ok(o) => {
                    let text = String::from_utf8_lossy(&o.stdout).into_owned();
                    for line in text.lines() {
                        tx.send(WizardInstallMsg::Log(line.to_string()));
                    }
                    if o.status.success() {
                        tx.send(WizardInstallMsg::Done(Ok(())));
                    } else {
                        let err = String::from_utf8_lossy(&o.stderr).into_owned();
                        tx.send(WizardInstallMsg::Done(Err(format!(
                            "install gagal ({}): {}",
                            o.status,
                            err.trim()
                        ))));
                    }
                }
                Err(e) => {
                    tx.send(WizardInstallMsg::Done(Err(format!(
                        "pkexec tidak bisa dijalankan: {e}"
                    ))));
                }
            }
        });
    }

    fn poll_wizard_install(&mut self) {
        let Some(rx) = self.wizard_install_rx.take() else {
            return;
        };
        let mut keep = true;
        while let Ok(msg) = rx.try_recv() {
            match msg {
                WizardInstallMsg::Log(line) => self.push_log_debug(format!("install: {line}")),
                WizardInstallMsg::Done(Ok(())) => {
                    keep = false;
                    self.installed_version = read_installed_version_file();
                    if crate::helper_client::default_socket_path().exists() {
                        self.push_log(format!(
                            "helper terpasang (komponen v{}), socket tersedia",
                            env!("CARGO_PKG_VERSION")
                        ));
                        self.notice = Some("Helper terpasang. Mode TUN siap dipakai.".into());
                    } else {
                        self.notice = Some(
                            "Install selesai tetapi socket helper belum terlihat. Coba tombol Cek lagi."
                                .into(),
                        );
                    }
                }
                WizardInstallMsg::Done(Err(e)) => {
                    keep = false;
                    self.notice = Some(e);
                }
            }
        }
        if keep {
            self.wizard_install_rx = Some(rx);
        }
    }

    fn start_register(&mut self) {
        let Some(account_id) = self.ensure_default_account_profile() else {
            return;
        };
        self.start_account_register(&account_id, IdentityMethod::Free, None);
    }

    fn connect(&mut self) {
        // Connect manual user = sesi baru: counter watchdog bersih.
        // Connect percobaan reconnect tidak mereset siklusnya.
        if !self.watchdog_reconnecting {
            self.watchdog.reset();
            self.watchdog_status = None;
        }
        self.connect_inner(true);
    }

    /// Sinkronkan endpoint Zero Trust akun dari config: baca
    /// endpoint_v4 hasil enroll (162.159.197.x), tulis
    /// endpoint_h2_v4 ke config agar core H2 men-dial node ZT,
    /// dan isi endpoint profil-profil akun itu. Mengembalikan
    /// endpoint ZT.
    fn zt_sync_endpoint(&mut self, account_id: &str) -> Result<String, String> {
        let account = self
            .store
            .account(account_id)
            .cloned()
            .ok_or_else(|| "akun Zero Trust tidak ditemukan".to_string())?;
        let config_path = paths::account_config_path(&account);
        let text = std::fs::read_to_string(&config_path)
            .map_err(|e| format!("config akun Zero Trust tidak terbaca: {e}"))?;
        let endpoint = zt_endpoint_v4_from_config(&text)?;
        let updated = apply_zt_h2_endpoints(&text)?;
        if updated != text {
            std::fs::write(&config_path, &updated)
                .map_err(|e| format!("gagal menulis endpoint_h2_v4 ke config akun: {e}"))?;
            set_config_permissions(&config_path);
            self.push_log(format!(
                "endpoint Zero Trust {endpoint} dipasang ke config (endpoint_h2_v4)"
            ));
        }
        let active_id = self.store.active_profile().map(|p| p.id.clone());
        for profile in self.store.profiles.iter_mut() {
            if profile.account_id == account_id {
                profile.settings.endpoint_v4 = endpoint.clone();
                if Some(&profile.id) == active_id.as_ref() {
                    self.settings.endpoint_v4 = endpoint.clone();
                }
            }
        }
        self.persist_store();
        save_settings(&self.settings);
        Ok(endpoint)
    }

    /// Siapkan percobaan connect Zero Trust (model George):
    /// endpoint 197.x dari config + urutan SNI [winner?, SNI ZT,
    /// SNI bug]. False = connect ditunda (enroll dulu).
    fn zt_prepare(&mut self) -> bool {
        let Some(account) = self.store.active_account().cloned() else {
            return true;
        };
        if account.kind != AccountKind::ZeroTrust {
            self.zt_attempts.clear();
            self.zt_endpoint = None;
            return true;
        }
        match self.zt_sync_endpoint(&account.id) {
            Ok(endpoint) => {
                let winner_sni = self
                    .settings
                    .winner
                    .as_ref()
                    .filter(|w| w.endpoint == endpoint)
                    .map(|w| w.sni.clone());
                self.zt_attempts = zt_attempt_snis(&self.settings.sni_bug, winner_sni.as_deref());
                self.zt_attempt_idx = 0;
                self.zt_endpoint = Some(endpoint.clone());
                self.zt_winner_saved = false;
                self.push_log(format!(
                    "Zero Trust: endpoint {endpoint}, urutan SNI percobaan: {}",
                    self.zt_attempts.join(", ")
                ));
                true
            }
            Err(e) => {
                // Endpoint ZT belum ada (config lama): enroll ulang
                // memperbaikinya; connect menyusul sesudah enroll.
                self.notice = Some(e.clone());
                self.push_log_warn(format!("endpoint Zero Trust belum siap: {e}"));
                self.pending_connect_after_enroll = true;
                self.start_enroll(&account.id);
                false
            }
        }
    }

    /// Settings efektif untuk percobaan connect saat ini: profil
    /// ZT memakai SNI percobaan + endpoint ZT dari config.
    fn effective_connect_settings(&self) -> Settings {
        let mut s = self.settings.clone();
        let is_zt = self
            .store
            .active_account()
            .map(|a| a.kind == AccountKind::ZeroTrust)
            .unwrap_or(false);
        if is_zt && !self.zt_attempts.is_empty() {
            if let Some(sni) = self.zt_attempts.get(self.zt_attempt_idx) {
                s.sni_bug = sni.clone();
            }
            s.winner = None;
            if let Some(ep) = &self.zt_endpoint {
                s.endpoint_v4 = ep.clone();
            }
        }
        s
    }

    /// Lanjut ke percobaan SNI ZT berikutnya bila kegagalan ini
    /// membenarkannya. Mengembalikan true bila percobaan berikutnya
    /// disiapkan (pemanggil membersihkan sesi lalu connect_inner).
    fn zt_advance_attempt(&mut self, detail: &str) -> bool {
        let kind = self
            .store
            .active_account()
            .map(|a| a.kind)
            .unwrap_or(AccountKind::Warp);
        if !should_zt_next_attempt(kind, detail, self.zt_attempt_idx, self.zt_attempts.len()) {
            return false;
        }
        let cur = self
            .zt_attempts
            .get(self.zt_attempt_idx)
            .cloned()
            .unwrap_or_default();
        let next = self
            .zt_attempts
            .get(self.zt_attempt_idx + 1)
            .cloned()
            .unwrap_or_default();
        self.push_log(format!(
            "SNI {cur} ditolak endpoint Zero Trust; mencoba SNI {next}…"
        ));
        self.zt_attempt_idx += 1;
        true
    }

    /// Pesan kegagalan akhir connect (ZT: sebut endpoint + semua
    /// SNI yang dicoba; selain itu klasifikasi existing).
    fn connect_failure_notice(&self, detail: &str) -> String {
        let kind = self
            .store
            .active_account()
            .map(|a| a.kind)
            .unwrap_or(AccountKind::Warp);
        if kind == AccountKind::ZeroTrust
            && is_handshake_failure(detail)
            && !self.zt_attempts.is_empty()
        {
            let attempted: Vec<String> = self
                .zt_attempts
                .iter()
                .take(self.zt_attempt_idx + 1)
                .cloned()
                .collect();
            return zt_attempts_failure_message(
                self.zt_endpoint.as_deref().unwrap_or("?"),
                &attempted,
                detail,
            );
        }
        connect_error_message(kind, detail)
    }

    /// Simpan kombinasi ZT yang warp aktif ke profil (winner) +
    /// pemberitahuan jujur soal SNI yang dipakai.
    fn zt_save_winner(&mut self) {
        if self.zt_winner_saved || self.zt_attempts.is_empty() {
            return;
        }
        let Some(endpoint) = self.zt_endpoint.clone() else {
            return;
        };
        let Some(sni) = self.zt_attempts.get(self.zt_attempt_idx).cloned() else {
            return;
        };
        let eff = self.effective_connect_settings();
        let winner = Winner {
            transport: eff.effective_transport(),
            connect_port: eff.effective_connect_port(),
            endpoint: endpoint.clone(),
            sni: sni.clone(),
        };
        self.settings.apply_diagnosis_winner(winner);
        self.settings.endpoint_v4 = endpoint.clone();
        self.persist_active_settings();
        self.zt_winner_saved = true;
        if sni.eq_ignore_ascii_case(ZERO_TRUST_SNI) {
            self.notice = Some(format!(
                "Terhubung lewat endpoint Zero Trust {endpoint} dengan SNI \
                 {ZERO_TRUST_SNI}. SNI bug tidak dipakai profil ini, jadi \
                 kuota aplikasi mungkin tidak terkonversi untuk profil \
                 Zero Trust ini."
            ));
        } else {
            self.notice = Some(format!(
                "Terhubung lewat endpoint Zero Trust {endpoint} dengan SNI \
                 bug {sni} — node Zero Trust menerima SNI bug, kuota \
                 aplikasi mungkin terkonversi untuk profil ini."
            ));
        }
        self.push_log(format!(
            "Zero Trust terhubung: endpoint {endpoint} SNI {sni} (tersimpan ke profil)"
        ));
    }

    fn connect_inner(&mut self, reset_zt_attempts: bool) {
        // Sisa sesi sebelumnya (core masih jalan sesudah Error) wajib
        // dibersihkan dulu, kalau tidak connect berikutnya menabrak
        // proses lama ("proses berjalan sebelumnya").
        if self.core.is_some() || self.tun_session_active() {
            self.push_log("membersihkan sisa sesi sebelumnya sebelum connect…".into());
            self.disconnect();
            if self.state != usque_logic::State::Disconnected {
                self.notice = Some(
                    "Sesi sebelumnya sedang dibersihkan. Tunggu sampai Terputus, lalu Hubungkan lagi."
                        .into(),
                );
                return;
            }
        }
        if let Err(e) = self.settings.validate() {
            self.notice = Some(format!("Settings tidak valid: {e}"));
            return;
        }
        if !self.registered() {
            self.notice = Some("Belum ada akun WARP. Tekan Register dulu.".into());
            return;
        }
        if let Some(acc) = self.store.active_account().cloned() {
            if acc.needs_enrollment() {
                // Akun ZT belum enrolled: handshake pasti ditolak.
                // Enroll dulu, connect menyusul sesudah sukses.
                self.pending_connect_after_enroll = true;
                self.notice = Some(
                    "Akun Zero Trust belum enroll device key. Menjalankan enroll dulu…".into(),
                );
                self.start_enroll(&acc.id);
                return;
            }
        }
        if matches!(self.state, usque_logic::State::CleanupFailed { .. }) {
            self.notice = Some(
                "Cleanup TUN sebelumnya gagal. Selesaikan cleanup dulu sebelum connect lagi."
                    .into(),
            );
            return;
        }
        if matches!(
            self.state,
            usque_logic::State::Connecting { .. }
                | usque_logic::State::Connected { .. }
                | usque_logic::State::Disconnecting
        ) {
            return;
        }
        if reset_zt_attempts {
            self.last_connect_error = None;
            self.zt_winner_saved = false;
            if !self.zt_prepare() {
                return;
            }
        }
        match self.mode {
            Mode::Tun => self.connect_tun(),
            Mode::Proxy => {
                self.apply(Event::Connect(Mode::Proxy));
                let eff = self.effective_connect_settings();
                let args = build_proxy_args(&eff);
                match CoreProc::spawn(
                    &paths::core_binary(),
                    &self.active_config_path(),
                    &args,
                    self.wake_ctx(),
                ) {
                    Ok((proc, rx)) => {
                        self.core = Some(proc);
                        self.core_rx = Some(rx);
                        self.push_log(format!(
                            "core {} jalan: {}",
                            self.settings.proxy_type.label_id(),
                            args.join(" ")
                        ));
                        // Core connect secara lazy: tunnel baru dibangun
                        // saat ada outbound activity. Cek trace lewat
                        // proxy adalah pemicunya sekaligus verifikasi F14.
                        self.push_log("memicu tunnel: cek trace lewat proxy…".into());
                        self.trace_rx = Some(fetch_trace_via_proxy_retry(
                            self.settings.proxy_type,
                            self.settings.proxy_port,
                            self.wake_ctx(),
                        ));
                    }
                    Err(e) => {
                        self.apply(Event::CoreError(e.clone()));
                        self.notice = Some(e);
                        self.sync_system_proxy();
                    }
                }
            }
        }
    }

    /// Mode sesi aktif: dari state bila Connecting/Connected, selain
    /// itu pilihan radio saat ini.
    fn active_mode(&self) -> Mode {
        match &self.state {
            usque_logic::State::Connecting { mode } => *mode,
            usque_logic::State::Connected { mode, .. } => *mode,
            _ => self.mode,
        }
    }

    fn tun_session_active(&self) -> bool {
        self.tun_tx.is_some() || matches!(self.state, usque_logic::State::CleanupFailed { .. })
    }

    /// Connect mode TUN: start_tun di thread latar lewat helper,
    /// hasil masuk lewat channel TunMsg (pola yang sama dengan proxy).
    fn connect_tun(&mut self) {
        // Core terpasang hilang: jangan start TUN yang pasti gagal
        // validasi; arahkan ke tombol Pasang ulang helper.
        if usque_logic::install_paths::needs_helper_reinstall(
            true,
            false,
            crate::helper_client::default_socket_path().exists(),
            usque_logic::install_paths::installed_core_candidates()
                .iter()
                .any(|p| p.exists()),
            self.helper_stage.as_deref() == Some("validasi")
                && self
                    .helper_message
                    .as_deref()
                    .is_some_and(|m| m.contains("core terpasang tidak ditemukan")),
        ) {
            self.notice = Some(
                "Core terpasang tidak ditemukan; pasang ulang helper lewat tombol \
                 \"Pasang ulang helper\" di Beranda."
                    .into(),
            );
            return;
        }
        let eff = self.effective_connect_settings();
        // Core yang di-spawn helper root harus core terpasang
        // (root-owned, terbaca root), bukan discovery GUI: dari
        // AppImage discovery menunjuk mount FUSE privat user yang
        // tidak terlihat root dan berubah tiap run (laporan
        // lapangan v0.1.2).
        let discovered = paths::core_binary();
        let helper_core = usque_logic::install_paths::resolve_helper_core_path(
            &discovered,
            &|p: &std::path::Path| p.exists(),
        )
        .unwrap_or_else(|| discovered.clone());
        self.push_log_debug(format!(
            "TUN: core_path untuk helper = {}",
            helper_core.display()
        ));
        let params = StartTunParams::from_settings(&eff, helper_core, self.active_config_path());
        self.apply(Event::Connect(Mode::Tun));
        let (tx, rx) = std::sync::mpsc::channel::<TunMsg>();
        let tx = WakeTx::new(tx, self.wake_ctx());
        let stop = Arc::new(AtomicBool::new(false));
        self.tun_rx = Some(rx);
        self.tun_tx = Some(tx.clone());
        self.tun_stop = Some(stop.clone());
        self.helper_stage = Some("start".into());
        self.helper_message = Some("menghubungi helper TUN…".into());
        self.push_log(format!(
            "TUN: start lewat helper (transport={} sni={} port={} endpoint={})",
            params.transport,
            if params.sni.is_empty() {
                "default"
            } else {
                &params.sni
            },
            params.connect_port,
            params.endpoint
        ));
        std::thread::spawn(move || tun_worker(params, tx, stop));
    }

    /// Sinkronisasi startup: tanya helper sekali. Daemon helper
    /// persisten (systemd), jadi TUN bisa sudah berjalan sebelum GUI
    /// dibuka; GUI mengadopsi sesi itu, bukan men-start yang baru.
    fn begin_startup_sync(&mut self) {
        if self.tun_tx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel::<TunMsg>();
        let tx = WakeTx::new(tx, self.wake_ctx());
        let stop = Arc::new(AtomicBool::new(false));
        self.tun_rx = Some(rx);
        self.tun_tx = Some(tx.clone());
        self.tun_stop = Some(stop.clone());
        std::thread::spawn(move || tun_startup_sync_worker(tx, stop));
    }

    /// Minta helper menghentikan TUN di thread latar. Pemanggil sudah
    /// menerapkan Event::Disconnect (state Disconnecting).
    fn begin_tun_stop(&mut self) {
        if let Some(stop) = &self.tun_stop {
            stop.store(true, Ordering::SeqCst);
        }
        if self.tun_tx.is_none() {
            let (tx, rx) = std::sync::mpsc::channel::<TunMsg>();
            self.tun_rx = Some(rx);
            self.tun_tx = Some(WakeTx::new(tx, self.wake_ctx()));
            self.tun_stop = Some(Arc::new(AtomicBool::new(true)));
        }
        if let Some(tx) = self.tun_tx.clone() {
            self.push_log("stop_tun dikirim ke helper".into());
            std::thread::spawn(move || tun_stop_worker(tx));
        }
        self.helper_stage = Some("cleanup".into());
        self.helper_message = Some("meminta helper menghentikan TUN…".into());
    }

    fn clear_tun_session(&mut self) {
        if let Some(stop) = &self.tun_stop {
            stop.store(true, Ordering::SeqCst);
        }
        self.tun_rx = None;
        self.tun_tx = None;
        self.tun_stop = None;
    }

    fn tray_available(&self) -> bool {
        self.tray.as_ref().map(|t| t.available()).unwrap_or(false)
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        let plan = restore_plan(self.backend);
        if self.backend == WindowBackend::X11 {
            // Pasangan unmap langsung: map langsung lewat x11rb.
            match crate::x11_hide::show(self.x11_window) {
                Ok(win) => {
                    self.x11_window = Some(win);
                    // Samakan state winit dengan map x11rb agar frame
                    // berikutnya tidak dianggap tersembunyi.
                    if plan.set_visible_true {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    }
                }
                Err(e) => {
                    self.push_log_warn(format!(
                        "map X11 langsung gagal ({e}); fallback Visible(true)"
                    ));
                    if plan.set_visible_true {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    }
                }
            }
        } else if plan.set_visible_true {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        }
        if plan.unminimize {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        }
        if plan.focus {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        if self.window_hidden {
            self.push_log_debug("jendela ditampilkan lagi dari tray".into());
        }
        self.window_hidden = false;
    }

    /// Sembunyikan jendela ke tray per backend. X11: unmap langsung
    /// lewat x11rb (Visible(false) root viewport tidak meng-unmap di
    /// eframe 0.32 — bukti lapangan), fallback Visible(false) bila
    /// unmap langsung gagal. Wayland native: minimize (hide_plan).
    fn hide_window(&mut self, ctx: &egui::Context) {
        let plan = hide_plan(self.backend);
        if plan.cancel_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        if plan.minimize {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        let mut how = "minimize+hide".to_string();
        if self.backend == WindowBackend::X11 {
            match crate::x11_hide::hide(self.x11_window) {
                Ok(win) => {
                    self.x11_window = Some(win);
                    // Visible(false) menyertai unmap: state winit
                    // konsisten tersembunyi sehingga swap buffer
                    // frame sisa tidak me-remap jendela (temuan m4).
                    if plan.set_visible_false {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                    }
                    how = format!("unmap X11 langsung (window {win:#x})");
                }
                Err(e) => {
                    self.push_log_warn(format!(
                        "unmap X11 langsung gagal ({e}); fallback Visible(false)"
                    ));
                    if plan.set_visible_false {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                    }
                    how = "Visible(false) fallback".to_string();
                }
            }
        } else if plan.set_visible_false {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        self.window_hidden = true;
        self.push_log_debug(format!(
            "jendela disembunyikan ke tray ({how}); TUN/proxy tetap jalan"
        ));
    }

    /// Proses perintah tray + semantik X/Keluar (F19) tiap frame.
    /// Sinkronkan submenu Profil tray dengan store (F25).
    fn sync_tray_profiles(&mut self) {
        if let Some(tray) = &mut self.tray {
            let profiles: Vec<(String, String)> = self
                .store
                .profiles
                .iter()
                .map(|p| (p.id.clone(), p.name.clone()))
                .collect();
            let active = self.store.active_profile().map(|p| p.id.clone());
            tray.set_profiles(profiles, active.as_deref());
        }
    }

    fn handle_tray(&mut self, ctx: &egui::Context) {
        let cmds: Vec<TrayCmd> = match &self.tray {
            Some(tray) => {
                let mut v = Vec::new();
                while let Some(cmd) = tray.poll_cmd() {
                    v.push(cmd);
                }
                v
            }
            None => Vec::new(),
        };
        {
            for cmd in cmds {
                match cmd {
                    TrayCmd::Show => self.show_window(ctx),
                    TrayCmd::ToggleShow => {
                        if self.window_hidden {
                            self.show_window(ctx);
                        } else {
                            self.hide_window(ctx);
                        }
                    }
                    TrayCmd::Connect => {
                        self.push_log_debug("tray: Hubungkan".into());
                        self.connect();
                        // Bila connect terhalang (belum register, settings
                        // tidak valid, CleanupFailed), tampilkan jendela
                        // agar notice-nya terlihat.
                        if self.notice.is_some() {
                            self.show_window(ctx);
                        }
                    }
                    TrayCmd::Disconnect => {
                        if self.watchdog_reconnecting {
                            // Putuskan di tengah backoff reconnect:
                            // batalkan siklusnya.
                            self.push_log_debug("tray: Putuskan (batalkan auto-reconnect)".into());
                            self.cancel_watchdog();
                            if self.session_active() {
                                self.disconnect();
                            }
                        } else if on_tray_disconnect(&self.state)
                            == DisconnectAction::StartDisconnect
                        {
                            self.push_log_debug("tray: Putuskan".into());
                            self.disconnect();
                        }
                    }
                    TrayCmd::SwitchProfile(id) => {
                        self.push_log_debug(format!("tray: ganti profil {id}"));
                        self.request_profile_switch(&id);
                        if self.switch_pending.is_some() {
                            // Konfirmasi putus butuh jendela terlihat.
                            self.show_window(ctx);
                        }
                    }
                    TrayCmd::Quit => {
                        self.quit_started = Some(Instant::now());
                        self.push_log_debug("tray: Stop & Keluar".into());
                        // Keluar langsung hanya bila benar-benar bersih:
                        // state terputus DAN tidak ada core/TUN hidup.
                        // State Error dengan core masih jalan (mis.
                        // sesudah error transien) wajib disconnect dulu,
                        // kalau tidak core/TUN yatim tertinggal dan GUI
                        // berikutnya mengadopsinya seolah tiba-tiba aktif.
                        let clean = matches!(self.state, usque_logic::State::Disconnected)
                            && self.core.is_none()
                            && !self.tun_session_active();
                        if clean {
                            self.log_quit_elapsed("langsung (sudah terputus)");
                            self.allow_close = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        } else {
                            self.quit_pending = true;
                            if self.state != usque_logic::State::Disconnecting {
                                self.disconnect();
                            }
                        }
                    }
                }
            }
        }
        // Keluar absolut: proses hanya keluar sesudah cleanup bersih.
        if self.quit_pending {
            if quit_may_proceed(&self.state) {
                self.quit_pending = false;
                self.log_quit_elapsed("sesudah cleanup bersih");
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else if matches!(self.state, usque_logic::State::CleanupFailed { .. }) {
                self.quit_pending = false;
                self.show_window(ctx);
                self.notice = Some(
                    "Keluar dibatalkan: cleanup gagal. Selesaikan cleanup dulu (Putuskan) sebelum keluar."
                        .into(),
                );
                self.push_log("tray Keluar dibatalkan: CleanupFailed".into());
            }
        }
        // Tombol X: sembunyi ke tray bila tersedia; selain itu tutup
        // proses seperti biasa (daemon helper tetap persisten).
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            let action = on_window_close(self.tray_available());
            self.push_log_debug(format!(
                "tombol X: close_requested, tray_available={}, aksi={action:?}, backend={:?}",
                self.tray_available(),
                self.backend
            ));
            match action {
                WindowCloseAction::HideToTray => self.hide_window(ctx),
                WindowCloseAction::ExitProcess => {}
            }
        }
        let tray_title = {
            let mut title = format!("Usque — {}", self.state.label_id());
            if let Some(p) = self.store.active_profile() {
                title.push_str(&format!(" · {}", p.name));
            }
            if matches!(self.state, usque_logic::State::Connected { .. })
                && self.active_mode() == Mode::Tun
            {
                title.push_str(&format!(
                    " · ↓{} ↑{}",
                    format_rate(self.traffic_rate.down_bps),
                    format_rate(self.traffic_rate.up_bps)
                ));
            }
            title
        };
        if let Some(tray) = &mut self.tray {
            tray.update(icon_kind(&self.state), tray_title);
        }
    }

    fn disconnect(&mut self) {
        // Putuskan oleh user/sistem (bukan siklus watchdog sendiri)
        // membatalkan auto-reconnect: watchdog tidak boleh
        // menyambung lagi sesi yang sengaja diputus.
        if !self.watchdog_disconnecting {
            self.cancel_watchdog();
        }
        if matches!(self.state, usque_logic::State::Disconnecting) {
            // Idempoten: stop worker sudah berjalan; jangan kirim
            // stop berulang (temuan lapangan 11 Desember 2026).
            self.push_log_debug("disconnect diabaikan: sudah Disconnecting".into());
            return;
        }
        if self.tun_session_active() {
            self.trace = None;
            self.apply(Event::Disconnect);
            self.disconnect_started = Some(Instant::now());
            self.disconnect_timeout_checked = None;
            self.disconnect_resent = false;
            self.force_stop_available = false;
            self.force_stop_in_flight = false;
            self.begin_tun_stop();
            self.push_log("memutuskan TUN lewat helper…".into());
            self.sync_system_proxy();
            return;
        }
        self.apply(Event::Disconnect);
        if let Some(mut core) = self.core.take() {
            core.stop();
        }
        self.core_rx = None;
        self.trace = None;
        self.apply(Event::CoreStopped);
        self.push_log("core dihentikan".into());
        // Proxy sistem tidak boleh menunjuk SOCKS/HTTP yang sudah mati.
        self.sync_system_proxy();
    }

    // --- Watchdog auto-reconnect (F26) ---
    //
    // Health check trace di thread pekerja + sampler trafik TUN
    // 1 detik. Sensitivitas Santai (bawaan, anti false-positive
    // laporan 31 Des 2026): trace 10 detik timeout 5 detik, veto
    // trafik rx mengalir, 3 gagal beruntun trafik rendah atau
    // stall 10 detik + 2 trace konfirmasi gagal -> reconnect,
    // cooldown 5 menit sesudah reconnect (macet keras menembus).
    // Cepat = angka lama v0.1.4. Keputusan murni di
    // usque_logic::watchdog; GUI mengeksekusi disconnect/connect
    // profil aktif yang sama.

    fn watchdog_enabled(&self) -> bool {
        self.store.auto_reconnect
            && !self.wizard_active
            && !self.uninstall_pending
            && self.uninstall_rx.is_none()
    }

    /// Mulai thread probe bila Connected dan watchdog aktif.
    fn start_watchdog(&mut self) {
        if self.watchdog_rx.is_some()
            || self.watchdog_reconnecting
            || !self.watchdog_enabled()
            || !matches!(self.state, usque_logic::State::Connected { .. })
        {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel::<WatchdogMsg>();
        let tx = WakeTx::new(tx, self.wake_ctx());
        let stop = Arc::new(AtomicBool::new(false));
        self.watchdog_cycle.store(false, Ordering::SeqCst);
        let stop_thread = stop.clone();
        let cycle = self.watchdog_cycle.clone();
        let mode = self.active_mode();
        let proxy_type = self.settings.proxy_type;
        let proxy_port = self.settings.proxy_port;
        let sensitivity = self.store.auto_reconnect_sensitivity;
        self.watchdog.set_sensitivity(sensitivity);
        std::thread::spawn(move || {
            watchdog_worker(
                tx,
                stop_thread,
                cycle,
                mode,
                proxy_type,
                proxy_port,
                sensitivity,
            )
        });
        self.watchdog_rx = Some(rx);
        self.watchdog_stop = Some(stop);
        let params = sensitivity.params();
        self.push_log_debug(format!(
            "watchdog aktif ({}): trace tiap {} detik (timeout {} detik)",
            sensitivity.label_id(),
            params.health_interval_secs,
            params.trace_timeout_secs
        ));
    }

    fn stop_watchdog_thread(&mut self) {
        if let Some(stop) = self.watchdog_stop.take() {
            stop.store(true, Ordering::SeqCst);
        }
        self.watchdog_rx = None;
        self.watchdog_cycle.store(false, Ordering::SeqCst);
    }

    /// Batalkan watchdog + siklus reconnect yang berjalan (user
    /// Putuskan, ganti profil, wizard, uninstall, toggle mati).
    fn cancel_watchdog(&mut self) {
        if self.watchdog_reconnecting {
            self.push_log("auto-reconnect dibatalkan".into());
        }
        self.stop_watchdog_thread();
        self.watchdog.user_cancel();
        self.watchdog_reconnecting = false;
        self.watchdog_disconnecting = false;
        self.watchdog_attempt_started = None;
        self.watchdog_backoff_until = None;
        self.watchdog_status = None;
    }

    /// Proses pesan thread watchdog + timer siklus reconnect.
    /// Dipanggil tiap frame sesudah poll_channels; Tick thread
    /// membangunkan frame saat tersembunyi selama siklus berjalan.
    fn poll_watchdog(&mut self) {
        let mut msgs = Vec::new();
        if let Some(rx) = &self.watchdog_rx {
            while let Ok(msg) = rx.try_recv() {
                msgs.push(msg);
            }
        }
        for msg in msgs {
            match msg {
                WatchdogMsg::Health {
                    ok,
                    obs,
                    physical_up,
                    latency_ms,
                    detail,
                } => self.on_watchdog_health(ok, obs, physical_up, latency_ms, detail),
                WatchdogMsg::Tick => {}
            }
        }
        // Sesi Connected tanpa thread probe (baru connect, toggle
        // baru dinyalakan): mulai watchdog.
        if !self.watchdog_reconnecting {
            if matches!(self.state, usque_logic::State::Connected { .. }) {
                self.start_watchdog();
            } else if self.watchdog_rx.is_some()
                && !matches!(self.state, usque_logic::State::Connecting { .. })
            {
                // Sesi berakhir (user disconnect / error): probe
                // berhenti, counter bersih untuk sesi berikutnya.
                self.stop_watchdog_thread();
                self.watchdog.reset();
                self.watchdog_status = None;
            }
            return;
        }
        // Siklus reconnect berjalan: nilai keadaan sesi saat ini.
        if matches!(self.state, usque_logic::State::CleanupFailed { .. }) {
            self.push_log_warn(
                "auto-reconnect berhenti: cleanup TUN gagal, selesaikan cleanup dulu".into(),
            );
            self.notice = Some(
                "Auto-reconnect berhenti karena cleanup TUN gagal. Selesaikan cleanup dulu.".into(),
            );
            self.cancel_watchdog();
            return;
        }
        match self.watchdog.phase() {
            WatchdogPhase::Reconnecting => {
                if self.watchdog_attempt_started.is_none() {
                    // Disconnect awal siklus selesai -> connect
                    // percobaan. Error saat disconnect awal (helper
                    // tidak responsif) = siklus berhenti jujur.
                    match self.state {
                        usque_logic::State::Disconnected => self.watchdog_connect_attempt(),
                        usque_logic::State::Error { .. } => {
                            self.push_log_warn(
                                "auto-reconnect berhenti: disconnect awal gagal".into(),
                            );
                            self.cancel_watchdog();
                        }
                        _ => {}
                    }
                } else if matches!(self.state, usque_logic::State::Error { .. }) {
                    // Percobaan connect gagal final. Percobaan SNI
                    // Zero Trust berikutnya masih bagian percobaan
                    // yang sama: handler ZT sudah connect ulang
                    // (state Connecting), jadi Error di sini berarti
                    // tidak ada percobaan ZT tersisa.
                    self.watchdog_attempt_failed("connect gagal".into());
                } else if self
                    .watchdog_attempt_started
                    .map(|t| t.elapsed() >= Duration::from_secs(60))
                    .unwrap_or(false)
                    && !self.pending_connect_after_enroll
                {
                    self.watchdog_attempt_failed(
                        "percobaan connect tidak terverifikasi warp aktif dalam 60 detik".into(),
                    );
                }
            }
            WatchdogPhase::Backoff
                if self
                    .watchdog_backoff_until
                    .map(|t| Instant::now() >= t)
                    .unwrap_or(false)
                    && matches!(
                        self.state,
                        usque_logic::State::Disconnected | usque_logic::State::Error { .. }
                    )
                    && self.core.is_none()
                    && !self.tun_session_active() =>
            {
                let physical_up = physical_network_up();
                self.on_watchdog_physical(physical_up);
                match self.watchdog.on_backoff_elapsed() {
                    WatchdogAction::StartReconnect { attempt, .. } => {
                        self.watchdog_backoff_until = None;
                        self.push_log(format!("auto-reconnect: percobaan {attempt} dimulai"));
                        self.watchdog_connect_attempt();
                    }
                    WatchdogAction::WaitForNetwork => {
                        self.watchdog_backoff_until = Some(Instant::now() + Duration::from_secs(5));
                        self.watchdog_status =
                            Some("Jaringan fisik hilang, auto-reconnect ditunda…".into());
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn on_watchdog_physical(&mut self, up: bool) {
        if up != self.watchdog_physical_up {
            self.watchdog_physical_up = up;
            if up {
                self.push_log("watchdog: jaringan fisik kembali".into());
            } else {
                self.push_log(
                    "watchdog: jaringan fisik hilang (hotspot mati?); auto-reconnect ditunda tanpa menghabiskan percobaan"
                        .into(),
                );
            }
        }
        let action = self.watchdog.on_physical_network(up);
        self.execute_watchdog_action(action);
    }

    fn on_watchdog_health(
        &mut self,
        ok: bool,
        obs: TrafficObservation,
        physical_up: bool,
        latency_ms: Option<u64>,
        detail: String,
    ) {
        if self.watchdog_reconnecting {
            return;
        }
        self.on_watchdog_physical(physical_up);
        if self.watchdog_reconnecting {
            return;
        }
        if ok {
            self.push_log_debug(format!(
                "watchdog: trace sehat{}",
                latency_ms
                    .map(|ms| format!(" ({ms} ms)"))
                    .unwrap_or_default()
            ));
        } else if physical_up {
            self.push_log(format!(
                "watchdog: trace gagal{} ({detail})",
                if obs.stall_secs > 0 {
                    format!(" + stall trafik {} detik", obs.stall_secs)
                } else {
                    String::new()
                }
            ));
        }
        let now_secs = self.watchdog_epoch.elapsed().as_secs();
        let action = self.watchdog.on_trace(ok, obs, now_secs);
        if !ok
            && physical_up
            && self.watchdog.phase() == WatchdogPhase::Suspect
            && !self.watchdog_reconnecting
        {
            self.watchdog_status = Some("Koneksi bermasalah terdeteksi, memeriksa ulang…".into());
        }
        self.execute_watchdog_action(action);
    }

    fn execute_watchdog_action(&mut self, action: WatchdogAction) {
        match action {
            WatchdogAction::None | WatchdogAction::WaitForNetwork => {
                if action == WatchdogAction::WaitForNetwork && !self.watchdog_physical_up {
                    self.watchdog_status =
                        Some("Jaringan fisik hilang, auto-reconnect ditunda…".into());
                }
            }
            WatchdogAction::StartReconnect { attempt, reason } => {
                self.push_log(format!(
                    "watchdog: keputusan reconnect ({}): {}",
                    self.watchdog.sensitivity().label_id(),
                    reason.describe_id()
                ));
                self.begin_watchdog_reconnect(attempt);
            }
            WatchdogAction::Vetoed { rx_avg_bps } => {
                self.push_log_debug(format!(
                    "watchdog: trace gagal diveto trafik sehat (rx rata-rata {rx_avg_bps} B/dtk); koneksi dianggap hidup"
                ));
                self.watchdog_status = None;
            }
            WatchdogAction::CooldownHeld { remaining_secs } => {
                self.push_log(format!(
                    "watchdog: koneksi bermasalah tetapi cooldown auto-reconnect masih {remaining_secs} detik; menunggu (macet keras tetap menembus)"
                ));
                self.watchdog_status = Some(format!(
                    "Koneksi bermasalah; auto-reconnect ditahan cooldown {remaining_secs} detik…"
                ));
            }
            WatchdogAction::ScheduleBackoff {
                attempt,
                delay_secs,
            } => {
                self.watchdog_backoff_until =
                    Some(Instant::now() + Duration::from_secs(delay_secs));
                self.watchdog_status = Some(format!(
                    "Koneksi macet terdeteksi, menyambung ulang (percobaan {} sesudah {delay_secs} detik)…",
                    attempt + 1
                ));
                self.push_log(format!(
                    "auto-reconnect: percobaan {attempt} gagal; backoff {delay_secs} detik"
                ));
            }
            WatchdogAction::Exhausted => {
                self.push_log_error("auto-reconnect gagal 5 kali; berhenti mencoba".into());
                self.notice = Some("Auto-reconnect gagal 5 kali; periksa jaringan/hotspot".into());
                self.stop_watchdog_thread();
                self.watchdog_reconnecting = false;
                self.watchdog_attempt_started = None;
                self.watchdog_backoff_until = None;
                self.watchdog_status = None;
            }
            WatchdogAction::Recovered => {
                self.push_log("watchdog: koneksi pulih, warp aktif lagi".into());
                self.watchdog_status = None;
            }
        }
    }

    /// Mulai siklus reconnect: putuskan sesi macet (cleanup jalur
    /// disconnect existing), connect menyusul saat Disconnected.
    fn begin_watchdog_reconnect(&mut self, attempt: u32) {
        if !matches!(self.state, usque_logic::State::Connected { .. }) {
            self.watchdog.reset();
            return;
        }
        self.mode = self.active_mode();
        self.watchdog_reconnecting = true;
        self.watchdog_attempt_started = None;
        self.watchdog_backoff_until = None;
        self.watchdog_cycle.store(true, Ordering::SeqCst);
        self.watchdog_status = Some(format!(
            "Koneksi macet terdeteksi, menyambung ulang (percobaan {attempt})…"
        ));
        self.push_log(format!(
            "koneksi macet terdeteksi; auto-reconnect percobaan {attempt}: memutuskan sesi…"
        ));
        self.watchdog_disconnecting = true;
        self.disconnect();
        self.watchdog_disconnecting = false;
    }

    /// Connect percobaan reconnect profil aktif yang sama.
    fn watchdog_connect_attempt(&mut self) {
        self.watchdog_attempt_started = Some(Instant::now());
        self.watchdog_status = Some(format!(
            "Koneksi macet terdeteksi, menyambung ulang (percobaan {})…",
            self.watchdog.attempts()
        ));
        self.push_log(format!(
            "auto-reconnect: menghubungkan kembali (percobaan {})…",
            self.watchdog.attempts()
        ));
        self.connect();
        // Connect ditolak seketika (settings/akun/cleanup): hitung
        // gagal sekarang, jangan menunggu deadline 60 detik.
        // Enroll ZT yang tertunda bukan kegagalan.
        if matches!(self.state, usque_logic::State::Disconnected)
            && !self.pending_connect_after_enroll
            && self.account_busy.is_none()
        {
            self.watchdog_attempt_failed("connect ditolak sebelum mulai".into());
        }
    }

    fn watchdog_attempt_failed(&mut self, detail: String) {
        self.watchdog_attempt_started = None;
        self.push_log_warn(format!("auto-reconnect: percobaan gagal ({detail})"));
        // Bersihkan sisa sesi percobaan sebelum backoff/connect
        // berikutnya (core proxy yatim / TUN setengah jalan).
        if self.core.is_some() || self.tun_session_active() {
            self.watchdog_disconnecting = true;
            self.disconnect();
            self.watchdog_disconnecting = false;
        }
        let action = self.watchdog.on_reconnect_failed();
        self.execute_watchdog_action(action);
    }

    /// Trace verifikasi membuktikan warp aktif sesudah reconnect.
    fn watchdog_succeeded(&mut self) {
        if !self.watchdog_reconnecting {
            return;
        }
        let action = self
            .watchdog
            .on_reconnect_succeeded(self.watchdog_epoch.elapsed().as_secs());
        self.watchdog_reconnecting = false;
        self.watchdog_attempt_started = None;
        self.watchdog_backoff_until = None;
        self.watchdog_status = None;
        self.stop_watchdog_thread();
        self.execute_watchdog_action(action);
        self.start_watchdog();
    }

    /// Ganti tipe proxy saat Connected{Proxy}: restart core dengan
    /// perintah tipe baru; proxy sistem di-restore oleh disconnect
    /// lalu di-apply ulang (tipe baru) saat Connected lagi.
    fn restart_proxy_core(&mut self) {
        if !matches!(
            self.state,
            usque_logic::State::Connected {
                mode: Mode::Proxy,
                ..
            }
        ) {
            return;
        }
        self.push_log(format!(
            "tipe proxy diganti ke {}; core di-restart…",
            self.settings.proxy_type.label_id()
        ));
        self.mode = Mode::Proxy;
        self.disconnect();
        self.connect();
    }

    fn start_diagnosis(&mut self) {
        if self.diag_rx.is_some() {
            return;
        }
        if !self.registered() {
            self.notice = Some("Diagnosa butuh akun WARP. Register dulu.".into());
            return;
        }
        let candidates: Vec<String> = if self.settings.sni_bug.trim().is_empty() {
            Vec::new()
        } else {
            vec![self.settings.sni_bug.trim().to_string()]
        };
        let zero_trust = self
            .store
            .active_account()
            .map(|a| a.kind == AccountKind::ZeroTrust)
            .unwrap_or(false);
        // Diagnosa ZT memakai endpoint 197.x dari config (dan
        // endpoint_h2_v4 config disinkronkan) — bukan endpoint
        // personal profil.
        let endpoint = if zero_trust {
            match self
                .store
                .active_account()
                .map(|a| a.id.clone())
                .and_then(|id| self.zt_sync_endpoint(&id).ok())
            {
                Some(ep) => ep,
                None => {
                    self.notice = Some(
                        "Endpoint Zero Trust belum siap; jalankan Perbarui enrollment dulu.".into(),
                    );
                    return;
                }
            }
        } else {
            self.settings.endpoint_v4.clone()
        };
        let config_path = self.active_config_path();
        let (tx, rx) = std::sync::mpsc::channel::<DiagMsg>();
        let tx = WakeTx::new(tx, self.wake_ctx());
        self.diag_rx = Some(rx);
        self.push_log("diagnosa otomatis dimulai…".into());
        std::thread::spawn(move || {
            let plan = plan_attempts_for(&endpoint, &candidates, zero_trust);
            let mut winner = None;
            for (i, attempt) in plan.iter().enumerate() {
                let local_port = 11081 + i as u16;
                tx.send(DiagMsg::Log(format!("mencoba {}", attempt.label_id())));
                match attempt_passes(attempt, local_port, &config_path) {
                    Ok(true) => {
                        tx.send(DiagMsg::Log(format!("LULUS: {}", attempt.label_id())));
                        winner = Some(attempt.to_winner());
                        break;
                    }
                    Ok(false) => {}
                    Err(e) => {
                        // Core tidak bisa dijalankan sama sekali: percobaan
                        // berikutnya pasti gagal juga, berhenti dengan
                        // alasan yang jelas alih-alih "tidak ada yang lulus".
                        tx.send(DiagMsg::Log(format!("diagnosa berhenti: {e}")));
                        break;
                    }
                }
            }
            tx.send(DiagMsg::Done(winner));
        });
    }

    /// Indikator trafik (F23). TUN: sampel counter usque0 tiap ±1
    /// detik saat jendela terlihat. Proxy: trace berkala ringan
    /// (±10 detik) sebagai indikasi aktivitas + latensi; kegagalannya
    /// tidak pernah memutus sesi.
    fn poll_traffic(&mut self) {
        let connected = matches!(self.state, usque_logic::State::Connected { .. });
        if !connected {
            self.traffic_start = None;
            self.traffic_prev = None;
            self.traffic_started_at = None;
            self.traffic_rate = TrafficRate {
                down_bps: 0.0,
                up_bps: 0.0,
            };
            self.traffic_history.clear();
            self.trace_latency_ms = None;
            self.latency_rx = None;
            return;
        }
        if self.window_hidden {
            return;
        }
        match self.active_mode() {
            Mode::Tun => {
                let due = self
                    .traffic_last_sample
                    .map(|t| t.elapsed() >= Duration::from_secs(1))
                    .unwrap_or(true);
                if due {
                    self.traffic_last_sample = Some(Instant::now());
                    if let Some(sample) = read_tun_traffic_sample() {
                        if self.traffic_start.is_none() {
                            self.traffic_start = Some(sample);
                            self.traffic_started_at = Some(Instant::now());
                        }
                        if let Some(prev) = self.traffic_prev {
                            self.traffic_rate = rate_between(&prev, &sample);
                            self.traffic_history.push(self.traffic_rate);
                        }
                        self.traffic_prev = Some(sample);
                    }
                }
            }
            Mode::Proxy => {
                if let Some(rx) = self.latency_rx.take() {
                    match rx.try_recv() {
                        Ok(Ok((info, ms))) => {
                            self.trace_latency_ms = Some(ms);
                            self.trace_last_at = Some(Instant::now());
                            if info.warp.is_warp() {
                                self.trace = Some(info);
                            }
                        }
                        Ok(Err(e)) => {
                            self.push_log_warn(format!(
                                "cek aktivitas proxy gagal (sesi tetap jalan): {e}"
                            ));
                            self.trace_last_at = Some(Instant::now());
                        }
                        Err(_) => self.latency_rx = Some(rx),
                    }
                }
                let due = self
                    .trace_last_at
                    .map(|t| t.elapsed() >= Duration::from_secs(10))
                    .unwrap_or(true);
                if due && self.latency_rx.is_none() {
                    self.trace_last_at = Some(Instant::now());
                    self.latency_rx = Some(fetch_trace_latency(
                        self.settings.proxy_type,
                        self.settings.proxy_port,
                        self.wake_ctx(),
                    ));
                }
            }
        }
    }

    /// Mulai uninstall bersih (F22) sesudah konfirmasi dua langkah.
    /// Path artefak uninstall yang benar-benar ada saat ini
    /// (daftar murni usque_logic::uninstall_removed_paths).
    fn existing_uninstall_paths() -> Vec<std::path::PathBuf> {
        usque_logic::uninstall_removed_paths(
            &paths::home_dir(),
            &paths::config_dir(),
            &paths::cache_dir(),
        )
        .into_iter()
        .filter(|p| p.exists())
        .collect()
    }

    fn start_uninstall(&mut self) {
        // Skrip uninstall selalu tersedia: discovery di disk atau
        // sematan binary (F27 Bug 2). Tidak ada lagi jalan buntu
        // "jalankan manual" dari GUI terpasang.
        let script = Self::uninstall_script_path();
        let facts = UninstallFacts {
            session_active: self.core.is_some()
                || self.tun_session_active()
                || matches!(
                    self.state,
                    usque_logic::State::Connecting { .. }
                        | usque_logic::State::Connected { .. }
                        | usque_logic::State::Disconnecting
                        | usque_logic::State::CleanupFailed { .. }
                ),
            script_available: true,
            delete_config: self.uninstall_delete_config,
        };
        let Some(plan) = plan_uninstall(&facts) else {
            // Tidak tercapai selama sematan ada; pesan manual hanya
            // bila kedua lapis gagal, dengan path absolut benar.
            self.notice = Some(
                "Skrip uninstall tidak tersedia. Jalankan manual:                  sudo bash /usr/share/usque-gui/scripts/uninstall-helper-dev.sh --yes"
                    .into(),
            );
            return;
        };
        self.cancel_watchdog();
        self.uninstall_confirm = false;
        self.uninstall_done = None;
        self.uninstall_before = Self::existing_uninstall_paths();
        self.push_log(format!(
            "uninstall dimulai: {} langkah{}",
            plan.len(),
            if facts.delete_config {
                " (termasuk hapus config)"
            } else {
                ""
            }
        ));
        if plan.contains(&UninstallStep::StopSession) {
            self.uninstall_pending = true;
            self.disconnect();
        } else {
            self.run_uninstall_script(script);
        }
    }

    fn run_uninstall_script(&mut self, script: Option<std::path::PathBuf>) {
        let (tx, rx) = std::sync::mpsc::channel::<WizardInstallMsg>();
        let tx = WakeTx::new(tx, self.wake_ctx());
        self.uninstall_rx = Some(rx);
        self.push_log(format!(
            "uninstall: menjalankan skrip via pkexec ({})",
            script
                .as_deref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "sematan binary".to_string())
        ));
        std::thread::spawn(move || {
            // Stage skrip uninstall ke direktori reguler di luar
            // mount AppImage agar root pkexec bisa membacanya.
            // Dua lapis: disk, lalu sematan binary (selalu ada).
            let staging = match crate::install_staging::stage_uninstall_payload_auto(
                script.as_deref(),
            ) {
                Ok((root, source)) => {
                    tx.send(WizardInstallMsg::Log(format!(
                        "payload uninstall di-stage ke {} (sumber: {source})",
                        root.display()
                    )));
                    root
                }
                Err(e) => {
                    tx.send(WizardInstallMsg::Done(Err(format!(
                            "staging payload uninstall gagal: {e}. Jalankan manual:                              sudo bash /usr/share/usque-gui/scripts/uninstall-helper-dev.sh --yes"
                        ))));
                    return;
                }
            };
            let staged_script = staging.join("scripts/uninstall-helper-dev.sh");
            let out = std::process::Command::new("pkexec")
                .arg("bash")
                .arg(&staged_script)
                .arg("--yes")
                .output();
            crate::install_staging::cleanup_staging(&staging);
            match out {
                Ok(o) => {
                    let text = String::from_utf8_lossy(&o.stdout).into_owned();
                    for line in text.lines() {
                        tx.send(WizardInstallMsg::Log(line.to_string()));
                    }
                    if o.status.success() {
                        tx.send(WizardInstallMsg::Done(Ok(())));
                    } else {
                        let err = String::from_utf8_lossy(&o.stderr).into_owned();
                        tx.send(WizardInstallMsg::Done(Err(format!(
                            "uninstall gagal ({}): {}",
                            o.status,
                            err.trim()
                        ))));
                    }
                }
                Err(e) => {
                    tx.send(WizardInstallMsg::Done(Err(format!(
                        "pkexec tidak bisa dijalankan: {e}"
                    ))));
                }
            }
        });
    }

    fn poll_uninstall(&mut self) {
        if self.uninstall_pending {
            if matches!(self.state, usque_logic::State::Disconnected)
                && self.core.is_none()
                && !self.tun_session_active()
            {
                self.uninstall_pending = false;
                let script = Self::uninstall_script_path();
                self.run_uninstall_script(script);
            } else if matches!(self.state, usque_logic::State::CleanupFailed { .. }) {
                self.uninstall_pending = false;
                self.push_log_error(
                    "uninstall dibatalkan: cleanup TUN gagal; selesaikan cleanup dulu".into(),
                );
                self.notice = Some(
                    "Uninstall dibatalkan: cleanup TUN gagal. Selesaikan cleanup                      (Putuskan) sebelum uninstall."
                        .into(),
                );
            }
        }
        let Some(rx) = self.uninstall_rx.take() else {
            return;
        };
        let mut keep = true;
        while let Ok(msg) = rx.try_recv() {
            match msg {
                WizardInstallMsg::Log(line) => self.push_log_debug(format!("uninstall: {line}")),
                WizardInstallMsg::Done(Ok(())) => {
                    keep = false;
                    // Verifikasi nyata: bandingkan path sebelum
                    // uninstall dengan keadaan sesudahnya.
                    let (removed, remaining) = usque_logic::uninstall_summary(
                        &self.uninstall_before,
                        &|p: &std::path::Path| p.exists(),
                    );
                    let mut summary =
                        format!("Uninstall selesai: {} artefak terhapus", removed.len());
                    if !removed.is_empty() {
                        summary.push_str(&format!(
                            " ({})",
                            removed
                                .iter()
                                .map(|p| p.display().to_string())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ));
                    }
                    summary.push('.');
                    if !remaining.is_empty() {
                        summary.push_str(&format!(
                            " Masih tersisa {}: {}.",
                            remaining.len(),
                            remaining
                                .iter()
                                .map(|p| p.display().to_string())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ));
                    }
                    if self.uninstall_delete_config {
                        match std::fs::remove_dir_all(paths::config_dir()) {
                            Ok(()) => {
                                summary.push_str(" Config dan akun WARP tersimpan juga dihapus.")
                            }
                            Err(e) => summary.push_str(&format!(
                                " Config gagal dihapus ({e}); hapus manual ~/.config/usque-gui."
                            )),
                        }
                    } else {
                        summary.push_str(
                            " Config dan akun WARP tersimpan tetap ada di ~/.config/usque-gui.",
                        );
                    }
                    self.installed_version = None;
                    self.helper_version = None;
                    self.push_log(summary.clone());
                    self.uninstall_done = Some(summary);
                }
                WizardInstallMsg::Done(Err(e)) => {
                    keep = false;
                    self.push_log_error(e.clone());
                    self.notice = Some(e);
                }
            }
        }
        if keep {
            self.uninstall_rx = Some(rx);
        }
    }

    /// Cari skrip uninstall di paket (discovery sama dengan install:
    /// zip, AppImage, dan instalasi sistem).
    fn uninstall_script_path() -> Option<std::path::PathBuf> {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|p| p.to_path_buf()));
        let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        usque_logic::pick_existing(
            usque_logic::script_candidates(exe_dir.as_deref(), &cwd, "uninstall-helper-dev.sh"),
            &|p: &std::path::Path| p.exists(),
        )
    }

    /// Perintah instance kedua (F27 Bug 3): tampilkan jendela, atau
    /// isi token ZT yang diteruskan handler.
    fn poll_instance(&mut self, ctx: &egui::Context) {
        let mut cmds = Vec::new();
        if let Some(rx) = &self.instance_rx {
            while let Ok(cmd) = rx.try_recv() {
                cmds.push(cmd);
            }
        }
        for cmd in cmds {
            match cmd {
                InstanceCmd::Show => {
                    self.push_log_debug(
                        "instance kedua meminta jendela ditampilkan; tidak membuat GUI/tray baru"
                            .into(),
                    );
                    self.show_window(ctx);
                }
                InstanceCmd::ZtToken { host, token } => {
                    self.apply_zt_callback_initial(host, token);
                    self.show_window(ctx);
                }
            }
        }
        // Versi helper dari status socket (sekali saat start).
        if let Some(rx) = &self.helper_version_rx {
            if let Ok(version) = rx.try_recv() {
                self.helper_version = version;
                self.helper_version_rx = None;
            }
        }
    }

    /// TUN sedang aktif (sesi helper berjalan)?
    fn tun_active(&self) -> bool {
        self.tun_session_active() && !matches!(self.state, usque_logic::State::CleanupFailed { .. })
    }

    fn start_update_check(&mut self, manual: bool) {
        if self.update_rx.is_some() || self.update_installing {
            return;
        }
        self.update_check_manual = manual;
        self.update_status = Some("Memeriksa update ke GitHub…".into());
        self.push_log("update: memeriksa rilis terbaru".into());
        self.update_rx = Some(crate::ota::check_latest(self.wake_ctx()));
    }

    fn ota_plan(&self, update_components: bool) -> OtaPlan {
        let (form, appimage_path, package_root) = crate::ota::detect_form();
        OtaPlan {
            form,
            appimage_path,
            package_root,
            update_components,
        }
    }

    /// Fase unduh+verifikasi OTA. Aman selagi TUN aktif: tidak ada
    /// file diganti, komponen tidak disentuh. `auto_install`
    /// Some(komponen) = langsung install sesudah unduh (TUN tidak
    /// aktif); None = tunggu konfirmasi user (TUN aktif).
    fn start_update_prepare(
        &mut self,
        release: usque_logic::ReleaseInfo,
        auto_install: Option<bool>,
    ) {
        if self.update_preparing || self.update_installing {
            return;
        }
        let plan = self.ota_plan(auto_install.unwrap_or(false));
        self.update_preparing = true;
        self.update_auto_install = auto_install;
        self.update_progress = None;
        self.update_installed = None;
        self.update_status = Some(format!(
            "Mengunduh update v{} ({})…",
            release.version,
            plan.form.label_id()
        ));
        self.push_log(format!(
            "update: unduh v{} dimulai (bentuk {})",
            release.version,
            plan.form.label_id()
        ));
        self.update_rx = Some(crate::ota::prepare_update(release, plan, self.wake_ctx()));
    }

    /// Install asset terverifikasi. Komponen hanya diperbarui
    /// saat TUN tidak aktif (pemanggil memastikan; jalur TUN aktif
    /// lewat konfirmasi + putuskan dulu).
    fn start_install_prepared(&mut self, prepared: OtaPrepared, update_components: bool) {
        if self.update_installing {
            return;
        }
        self.update_installing = true;
        self.update_prepared = None;
        self.update_status = Some(format!("Menginstall update v{}…", prepared.release.version));
        self.push_log(format!(
            "update: install v{} dimulai (komponen terpasang: {})",
            prepared.release.version,
            if update_components {
                "diperbarui"
            } else {
                "nanti"
            }
        ));
        self.update_rx = Some(crate::ota::install_prepared(
            prepared,
            update_components,
            self.wake_ctx(),
        ));
    }

    /// Konfirmasi install lengkap saat TUN aktif: putuskan cleanup
    /// terverifikasi, update komponen+GUI, sambung lagi profil
    /// yang sama otomatis, laporkan tiap tahap.
    fn confirm_update_full(&mut self, prepared: OtaPrepared) {
        self.update_pending_prepared = Some(prepared);
        self.update_prepared = None;
        self.update_reconnect_after = true;
        self.update_status = Some(
            "Tahap 1/3: memutuskan TUN (cleanup terverifikasi) sebelum update komponen…".into(),
        );
        self.push_log(
            "update: TUN diputuskan dulu agar komponen tidak diperbarui di tengah sesi aktif"
                .into(),
        );
        self.disconnect();
    }

    fn poll_ota(&mut self) {
        // Hasil sambung-lagi sesudah update dilaporkan jujur.
        if self.update_reconnect_watch {
            match &self.state {
                usque_logic::State::Connected {
                    mode: Mode::Tun, ..
                } => {
                    self.update_reconnect_watch = false;
                    self.update_status = Some(
                        "Update selesai dan TUN tersambung lagi. Tekan Restart sekarang                          untuk membuka GUI versi baru (TUN tetap jalan)."
                            .into(),
                    );
                    self.push_log("update: TUN tersambung lagi sesudah update".into());
                }
                usque_logic::State::Error { stage, detail } => {
                    self.update_reconnect_watch = false;
                    let msg = format!(
                        "Sambung lagi sesudah update GAGAL (stage {stage:?}: {detail}).                          Update-nya sendiri terpasang; tekan Hubungkan di Beranda                          untuk mencoba manual."
                    );
                    self.update_status = Some(msg.clone());
                    self.notice = Some(msg.clone());
                    self.push_log_error(msg);
                }
                _ => {}
            }
        }
        // Install lengkap menunggu TUN benar-benar terputus bersih.
        if self.update_pending_prepared.is_some()
            && matches!(self.state, usque_logic::State::Disconnected)
            && !self.tun_session_active()
            && self.core.is_none()
        {
            let prepared = self.update_pending_prepared.take().unwrap();
            self.push_log("update: TUN terputus bersih; tahap 2/3 install update".into());
            self.update_status = Some("Tahap 2/3: menginstall update…".into());
            self.start_install_prepared(prepared, true);
        } else if self.update_pending_prepared.is_some()
            && matches!(self.state, usque_logic::State::CleanupFailed { .. })
        {
            // Unduhan dipertahankan: user bisa konfirmasi lagi
            // sesudah cleanup beres.
            self.update_prepared = self.update_pending_prepared.take();
            self.update_reconnect_after = false;
            self.update_status = Some(
                "Update dibatalkan: cleanup TUN gagal. Selesaikan cleanup (Putuskan) dulu.".into(),
            );
            self.push_log_error("update dibatalkan: cleanup TUN gagal".into());
        }
        let Some(rx) = self.update_rx.take() else {
            return;
        };
        let mut keep = true;
        while let Ok(msg) = rx.try_recv() {
            match msg {
                OtaMsg::Log(line) => self.push_log(line),
                OtaMsg::DebugLog(line) => self.push_log_debug(line),
                OtaMsg::Progress { downloaded, total } => {
                    self.update_progress = Some((downloaded, total));
                }
                OtaMsg::CheckDone(Ok(Some(release))) => {
                    keep = false;
                    let dismissed = self.store.dismissed_update_version.as_deref()
                        == Some(release.version.to_string().as_str());
                    if dismissed && !self.update_check_manual {
                        self.push_log_debug(format!(
                            "update v{} tersedia tetapi dipilih tetap di versi ini",
                            release.version
                        ));
                        self.update_status = None;
                    } else {
                        self.push_log(format!(
                            "update: versi baru v{} tersedia (berjalan v{})",
                            release.version,
                            env!("CARGO_PKG_VERSION")
                        ));
                        self.update_status = Some(format!(
                            "Update v{} tersedia. Lihat Pengaturan > Update untuk install.",
                            release.version
                        ));
                        if !self.update_check_manual {
                            self.notice = Some(format!(
                                "Update Usque GUI v{} tersedia. Buka Pengaturan > Update                                  untuk melihat catatan rilis dan install.",
                                release.version
                            ));
                        }
                        self.update_release = Some(release);
                    }
                }
                OtaMsg::CheckDone(Ok(None)) => {
                    keep = false;
                    self.update_release = None;
                    self.update_status = Some(format!(
                        "Sudah versi terbaru (v{}).",
                        env!("CARGO_PKG_VERSION")
                    ));
                    self.push_log("update: sudah versi terbaru".into());
                }
                OtaMsg::CheckDone(Err(e)) => {
                    keep = false;
                    self.update_status = Some(e.clone());
                    self.push_log_warn(e);
                }
                OtaMsg::PreparedDone(Ok(prepared)) => {
                    keep = false;
                    self.update_preparing = false;
                    self.update_progress = None;
                    self.push_log(format!(
                        "update: unduhan v{} terverifikasi dan siap install",
                        prepared.release.version
                    ));
                    if let Some(components) = self.update_auto_install.take() {
                        self.start_install_prepared(prepared, components);
                    } else {
                        self.update_status = Some(format!(
                            "Unduhan update v{} terverifikasi. Konfirmasi install di bawah.",
                            prepared.release.version
                        ));
                        self.update_prepared = Some(prepared);
                    }
                }
                OtaMsg::PreparedDone(Err(e)) => {
                    keep = false;
                    self.update_preparing = false;
                    self.update_auto_install = None;
                    self.update_progress = None;
                    self.update_status = Some(format!("Unduh update gagal: {e}"));
                    self.push_log_error(format!("unduh update gagal: {e}"));
                    self.notice = Some(format!("Unduh update gagal: {e}"));
                }
                OtaMsg::InstallDone(Ok(installed)) => {
                    keep = false;
                    self.update_installing = false;
                    self.update_progress = None;
                    self.update_release = None;
                    self.installed_version = read_installed_version_file();
                    self.update_status = Some(installed.summary.clone());
                    self.push_log(format!(
                        "{} (komponen terpasang: {})",
                        installed.summary,
                        if installed.components_updated {
                            "diperbarui"
                        } else {
                            "belum"
                        }
                    ));
                    self.update_installed = Some(installed);
                    if self.update_reconnect_after {
                        self.update_reconnect_after = false;
                        self.mode = Mode::Tun;
                        self.push_log(
                            "update: tahap 3/3 menyambung lagi TUN profil yang sama".into(),
                        );
                        self.update_status = Some(
                            "Update terpasang. Menyambung lagi TUN profil yang sama…                              sesudah terhubung, tekan Restart sekarang (TUN tetap jalan)."
                                .into(),
                        );
                        self.connect();
                    }
                }
                OtaMsg::InstallDone(Err(e)) => {
                    keep = false;
                    self.update_installing = false;
                    self.update_progress = None;
                    self.update_status = Some(format!("Install update gagal: {e}"));
                    self.push_log_error(format!("install update gagal: {e}"));
                    self.notice = Some(format!("Install update gagal: {e}"));
                    if self.update_reconnect_after {
                        // Kembalikan konektivitas user walau update
                        // gagal di tengah jalan.
                        self.update_reconnect_after = false;
                        self.mode = Mode::Tun;
                        self.push_log("update gagal; menyambung lagi TUN profil yang sama".into());
                        self.update_reconnect_watch = true;
                        self.connect();
                    }
                }
            }
        }
        if keep {
            self.update_rx = Some(rx);
        }
    }

    /// Restart GUI saja sesudah OTA: proses baru versi baru dibuka,
    /// GUI lama keluar bersih. TUN aktif TIDAK diputus (daemon
    /// helper tetap jalan, GUI baru mengadopsi sesi). Proxy aktif
    /// berhenti (core adalah anak GUI) dan proxy sistem dipulihkan.
    fn restart_gui(&mut self, ctx: &egui::Context) {
        let Some(installed) = self.update_installed.clone() else {
            return;
        };
        let target = installed.restart_target.clone();
        self.cancel_watchdog();
        if self.core.is_some() {
            self.push_log(
                "restart GUI: proxy berhenti (core anak GUI); hubungkan lagi di GUI baru".into(),
            );
            if let Some(mut core) = self.core.take() {
                core.stop();
            }
            self.core_rx = None;
            self.state = usque_logic::State::Disconnected;
            self.sync_system_proxy();
        }
        if self.tun_active() {
            self.push_log(
                "restart GUI saja: TUN tetap jalan lewat daemon helper dan diadopsi GUI baru"
                    .into(),
            );
        }
        use std::os::unix::process::CommandExt;
        let spawned = std::process::Command::new(&target)
            .env("USQUE_INSTANCE_RESTART", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0)
            .spawn();
        match spawned {
            Ok(_) => {
                self.push_log(format!(
                    "restart GUI: membuka {} lalu keluar",
                    target.display()
                ));
                self.quit_pending = false;
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(e) => {
                self.notice = Some(format!(
                    "Restart gagal membuka {}: {e}. Tutup GUI ini dan buka lagi manual.",
                    target.display()
                ));
                self.push_log_error(format!("restart GUI gagal: {e}"));
            }
        }
    }

    fn poll_channels(&mut self, ctx: &egui::Context) {
        let mut request_repaint = false;
        self.poll_instance(ctx);
        self.poll_ota();
        self.poll_wizard_install();
        self.poll_uninstall();
        // Tes wizard lolos begitu sesi terhubung dan trace membuktikan
        // warp aktif (On/Plus).
        if self.wizard_active
            && !self.wizard_test_passed
            && matches!(self.state, usque_logic::State::Connected { .. })
            && matches!(
                self.trace.as_ref().map(|t| t.warp),
                Some(WarpStatus::On) | Some(WarpStatus::Plus)
            )
        {
            self.wizard_test_passed = true;
            self.push_log("wizard: tes koneksi lolos (warp aktif)".into());
        }
        // Receiver diambil sementara agar handler boleh meminjam self mutable.
        if let Some(rx) = self.core_rx.take() {
            let mut keep = true;
            while let Ok(msg) = rx.try_recv() {
                request_repaint = true;
                match msg {
                    CoreMsg::Line(line) => {
                        if let Some(ev) = parse_status_line(&line) {
                            match ev.kind() {
                                StatusKind::Connected => {
                                    self.apply(Event::CoreConnected {
                                        since_unix: now_unix(),
                                    });
                                    self.push_log(format!(
                                        "terhubung: transport={} endpoint={}",
                                        ev.transport.as_deref().unwrap_or("?"),
                                        ev.endpoint.as_deref().unwrap_or("?")
                                    ));
                                    self.sync_system_proxy();
                                    if self.trace_rx.is_none() && self.trace.is_none() {
                                        self.trace_rx = Some(fetch_trace_via_proxy(
                                            self.settings.proxy_type,
                                            self.settings.proxy_port,
                                            self.wake_ctx(),
                                        ));
                                    }
                                }
                                StatusKind::Disconnected => {
                                    self.push_log(
                                        "tunnel terputus, core mencoba reconnect…".into(),
                                    );
                                }
                                StatusKind::Error => {
                                    let detail = format!(
                                        "{}: {}",
                                        ev.code.as_deref().unwrap_or("error"),
                                        ev.message.as_deref().unwrap_or("")
                                    );
                                    self.last_connect_error = Some(detail.clone());
                                    // Akun ZT + key mismatch =
                                    // enrollment belum lengkap: beri
                                    // jalan keluar, bukan error mentah.
                                    let kind = self
                                        .store
                                        .active_account()
                                        .map(|a| a.kind)
                                        .unwrap_or(AccountKind::Warp);
                                    let classified = connect_error_message(kind, &detail);
                                    if classified != detail {
                                        self.push_log_warn(format!("connect gagal: {classified}"));
                                        self.notice = Some(classified);
                                    }
                                    self.apply(Event::CoreError(detail));
                                    self.sync_system_proxy();
                                }
                                StatusKind::Unknown => {}
                            }
                        } else {
                            self.push_log(line);
                        }
                    }
                    CoreMsg::Exited => {
                        keep = false;
                        if matches!(
                            self.state,
                            usque_logic::State::Connecting { .. }
                                | usque_logic::State::Connected { .. }
                        ) {
                            self.apply(Event::CoreDied("core berhenti".into()));
                            self.sync_system_proxy();
                            // Zero Trust: core mati sesudah error
                            // handshake -> percobaan SNI berikutnya.
                            let probe = self
                                .last_connect_error
                                .clone()
                                .unwrap_or_else(|| "core berhenti".to_string());
                            if self.zt_advance_attempt(&probe) {
                                self.disconnect_core_only();
                                self.connect_inner(false);
                            }
                        }
                    }
                }
            }
            if keep {
                self.core_rx = Some(rx);
            }
        }
        if let Some(rx) = self.tun_rx.take() {
            let mut keep = true;
            while let Ok(msg) = rx.try_recv() {
                request_repaint = true;
                if !self.handle_tun_msg(msg) {
                    keep = false;
                    break;
                }
            }
            if keep {
                self.tun_rx = Some(rx);
            }
        }
        // Timeout disconnect: helper tidak mengonfirmasi berhenti
        // dalam 20 dtk -> kirim stop_tun ulang + query status;
        // 10 dtk berikutnya helper masih sibuk -> tombol Paksa
        // berhenti tampil. Tidak pernah stuck Disconnecting tanpa
        // jalan keluar (temuan lapangan m9).
        if matches!(self.state, usque_logic::State::Disconnecting) {
            let started = self.disconnect_started.get_or_insert_with(Instant::now);
            let elapsed = started.elapsed();
            let last_check = self.disconnect_timeout_checked;
            let interval = if self.disconnect_resent {
                Duration::from_secs(10)
            } else {
                Duration::from_secs(20)
            };
            let due = elapsed >= Duration::from_secs(20)
                && last_check.map(|t| t.elapsed() >= interval).unwrap_or(true);
            if due {
                self.disconnect_timeout_checked = Some(Instant::now());
                if !self.disconnect_resent {
                    self.disconnect_resent = true;
                    self.push_log(
                        "timeout disconnect 20 detik: mengirim stop_tun ulang dan memeriksa status helper…"
                            .into(),
                    );
                    if let Some(tx) = self.tun_tx.clone() {
                        std::thread::spawn(move || tun_stop_worker(tx));
                    }
                } else {
                    self.push_log("timeout disconnect: memeriksa status helper lagi…".into());
                }
                if let Some(tx) = self.tun_tx.clone() {
                    std::thread::spawn(move || {
                        let client = HelperClient::from_env();
                        let msg = match client.status() {
                            Ok(resp) => match map_helper_state(&resp) {
                                HelperOutcome::Disconnected { .. } => TunMsg::StopTimeoutStatus {
                                    session_gone: true,
                                    cleanup_failed: None,
                                    detail: "helper disconnected".into(),
                                    unresponsive: false,
                                },
                                HelperOutcome::Error { stage, detail } => {
                                    TunMsg::StopTimeoutStatus {
                                        session_gone: true,
                                        cleanup_failed: None,
                                        detail: format!("[{stage}] {detail}"),
                                        unresponsive: false,
                                    }
                                }
                                HelperOutcome::CleanupFailed { detail } => {
                                    TunMsg::StopTimeoutStatus {
                                        session_gone: false,
                                        cleanup_failed: Some(detail),
                                        detail: "cleanup gagal".into(),
                                        unresponsive: false,
                                    }
                                }
                                HelperOutcome::Connected { .. } => TunMsg::StopTimeoutStatus {
                                    session_gone: false,
                                    cleanup_failed: None,
                                    detail: "helper masih connected".into(),
                                    unresponsive: false,
                                },
                                HelperOutcome::InProgress { stage, .. } => {
                                    TunMsg::StopTimeoutStatus {
                                        session_gone: false,
                                        cleanup_failed: None,
                                        detail: format!("helper sibuk: {stage}"),
                                        unresponsive: false,
                                    }
                                }
                            },
                            Err(e) => TunMsg::StopTimeoutStatus {
                                session_gone: e.is_missing(),
                                cleanup_failed: None,
                                detail: e.user_message(),
                                unresponsive: !e.is_missing(),
                            },
                        };
                        tx.send(msg);
                    });
                }
            }
        }
        if let Some(rx) = self.trace_rx.take() {
            match rx.try_recv() {
                Ok(result) => {
                    request_repaint = true;
                    match result {
                        Ok(info) => {
                            if info.warp.is_warp() {
                                // Trace lewat SOCKS yang memicu tunnel:
                                // warp aktif berarti connect proxy tuntas
                                // walau event connected core belum tiba.
                                if matches!(
                                    self.state,
                                    usque_logic::State::Connecting { mode: Mode::Proxy }
                                ) {
                                    self.apply(Event::CoreConnected {
                                        since_unix: now_unix(),
                                    });
                                    self.sync_system_proxy();
                                }
                                self.push_log(format!(
                                    "verifikasi WARP: warp aktif, egress {} ({})",
                                    info.ip.as_deref().unwrap_or("?"),
                                    info.loc.as_deref().unwrap_or("?")
                                ));
                                self.trace = Some(info);
                                // Kombinasi ZT yang warp aktif
                                // disimpan ke profil.
                                self.zt_save_winner();
                                // Warp aktif terverifikasi sesudah
                                // reconnect watchdog = siklus selesai.
                                self.watchdog_succeeded();
                            } else {
                                self.on_trace_failed("trace menunjukkan warp tidak aktif".into());
                            }
                        }
                        Err(e) => {
                            self.on_trace_failed(e);
                        }
                    }
                }
                Err(_) => self.trace_rx = Some(rx),
            }
        }
        if let Some(rx) = self.register_rx.take() {
            match rx.try_recv() {
                Ok(result) => {
                    request_repaint = true;
                    if self.enroll_applying {
                        // Hasil `enroll` device key Zero Trust.
                        self.enroll_applying = false;
                        let account_id = self.register_account_id.take();
                        self.account_busy = None;
                        match result {
                            Ok(_) => {
                                let mut zt_sync_err: Option<String> = None;
                                if let Some(id) = &account_id {
                                    if let Some(acc) =
                                        self.store.accounts.iter_mut().find(|a| &a.id == id)
                                    {
                                        acc.enrolled = true;
                                    }
                                    self.persist_store();
                                    // Endpoint ZT hasil enroll (197.x)
                                    // dipasang ke config + profil.
                                    match self.zt_sync_endpoint(id) {
                                        Ok(ep) => {
                                            self.push_log(format!(
                                                "enroll: endpoint Zero Trust {ep} terpasang"
                                            ));
                                        }
                                        Err(e) => {
                                            self.push_log_warn(format!(
                                                "enroll selesai tetapi endpoint ZT belum siap: {e}"
                                            ));
                                            zt_sync_err = Some(e);
                                        }
                                    }
                                }
                                self.notice = Some(match zt_sync_err {
                                    Some(e) => e,
                                    None => "Device key Zero Trust ter-enroll. Akun siap dipakai."
                                        .into(),
                                });
                                self.push_log("enroll: device key terdaftar".into());
                                if self.wizard_active {
                                    self.identity_phase = identity_phase_on_submit_end();
                                    self.wizard_reconcile_identity();
                                }
                                if self.pending_connect_after_enroll {
                                    self.pending_connect_after_enroll = false;
                                    self.connect();
                                }
                            }
                            Err(e) => {
                                let redacted = redact_secrets(&e);
                                self.push_log_warn(format!("enroll device key gagal: {redacted}"));
                                self.notice = Some(
                                    "Enroll device key gagal; akun ditandai belum valid. Tekan tombol Perbarui enrollment di Akun & Profil untuk mencoba lagi."
                                        .into(),
                                );
                                self.pending_connect_after_enroll = false;
                                if self.wizard_active {
                                    self.identity_phase = identity_phase_on_submit_end();
                                    self.wizard_reconcile_identity();
                                }
                            }
                        }
                    } else if self.license_applying {
                        // Hasil `account set`: akun gratis tetap ada
                        // apa pun hasilnya; lisensi gagal = peringatan.
                        self.license_applying = false;
                        self.license_pending = None;
                        self.license_text.clear();
                        self.new_account_license.clear();
                        self.account_busy = None;
                        self.register_account_id = None;
                        match result {
                            Ok(_) => {
                                self.notice = Some("License key WARP+ terpasang.".into());
                                self.push_log("wizard: license key WARP+ terpasang".into());
                            }
                            Err(e) => {
                                // Temuan m4: error mentah membingungkan.
                                // Klasifikasikan, tampilkan pemberitahuan
                                // kuning yang jelas; raw hanya ke Debug.
                                let raw = redact_secrets(&e);
                                self.push_log_debug(format!("license key gagal (raw): {raw}"));
                                let kind = classify_license_failure(&raw);
                                let key = license_failure_key(&raw);
                                if !self.license_dismissed.contains(&key)
                                    && !self.license_dismissed.contains(&format!("{kind:?}"))
                                {
                                    self.license_notice = Some(license_notice(kind));
                                }
                                self.push_log_warn(format!(
                                    "lisensi WARP+ ditolak ({kind:?}); akun gratis aktif"
                                ));
                            }
                        }
                        self.wizard_reconcile_identity();
                    } else {
                        match result {
                            Ok(_) => {
                                let was_zt = self.register_zt;
                                self.register_zt = false;
                                // Config akun yang baru register: 0600.
                                let cfg = self
                                    .register_account_id
                                    .as_deref()
                                    .and_then(|id| self.store.account(id))
                                    .map(paths::account_config_path)
                                    .unwrap_or_else(|| self.active_config_path());
                                set_config_permissions(&cfg);
                                if was_zt {
                                    // Register --jwt saja belum
                                    // mendaftarkan device key: enroll
                                    // wajib menyusul (temuan lapangan
                                    // 11 Desember 2026).
                                    let account_id =
                                        self.register_account_id.clone().unwrap_or_default();
                                    self.notice = Some(
                                        "Akun Zero Trust terdaftar; enroll device key…".into(),
                                    );
                                    self.push_log(
                                        "register Zero Trust sukses; enroll device key…".into(),
                                    );
                                    self.enroll_applying = true;
                                    let device_name = self
                                        .store
                                        .account(&account_id)
                                        .map(|a| a.name.clone())
                                        .unwrap_or_default();
                                    self.register_rx = Some(run_once(
                                        paths::core_binary(),
                                        cfg,
                                        build_enroll_args(&device_name),
                                        self.wake_ctx(),
                                    ));
                                    if self.wizard_active {
                                        self.identity_phase = identity_phase_on_submit_end();
                                    }
                                } else {
                                    self.notice = Some("Akun WARP terdaftar.".into());
                                    if let Some(key) = self.license_pending.clone() {
                                        // Pasang lisensi ke akun yang baru
                                        // register (wizard maupun layar Akun).
                                        self.license_applying = true;
                                        self.register_rx = Some(run_once(
                                            paths::core_binary(),
                                            cfg,
                                            build_account_set_args(&key),
                                            self.wake_ctx(),
                                        ));
                                        self.push_log("memasang license key WARP+…".into());
                                    } else {
                                        self.account_busy = None;
                                        self.register_account_id = None;
                                        if self.wizard_active {
                                            self.identity_phase = identity_phase_on_submit_end();
                                            self.wizard_reconcile_identity();
                                        }
                                    }
                                    if self.wizard_active && self.license_applying {
                                        self.identity_phase = identity_phase_on_submit_end();
                                    }
                                }
                            }
                            Err(e) => {
                                self.account_busy = None;
                                self.register_account_id = None;
                                let redacted = redact_secrets(&e);
                                if self.register_zt {
                                    // Token enrollment berumur menit:
                                    // arahkan ambil token baru.
                                    let kind = classify_zero_trust_register_failure(&redacted);
                                    self.push_log_warn(format!(
                                        "register Zero Trust gagal ({kind:?}); saran token baru ditampilkan"
                                    ));
                                    self.notice = Some(zero_trust_failure_advice(kind).into());
                                }
                                let was_zt = self.register_zt;
                                self.register_zt = false;
                                // Register gagal bukan kegagalan sesi:
                                // sesi TUN/proxy yang berjalan tidak
                                // boleh ikut Error. Saran ZT di atas
                                // (token baru) tidak ditimpa pesan umum.
                                if !was_zt {
                                    self.notice = Some(format!("Register gagal: {redacted}"));
                                }
                                if self.wizard_active {
                                    // Hasil belum pasti: tawarkan Periksa
                                    // hasil sebelum Register lagi.
                                    self.identity_phase = identity_phase_on_interrupted();
                                    self.license_pending = None;
                                }
                            }
                        }
                    }
                }
                Err(_) => self.register_rx = Some(rx),
            }
        }
        if let Some(rx) = self.diag_rx.take() {
            let mut done = false;
            while let Ok(msg) = rx.try_recv() {
                request_repaint = true;
                match msg {
                    DiagMsg::Log(l) => self.push_log(l),
                    DiagMsg::Done(winner) => {
                        done = true;
                        match winner {
                            Some(w) => {
                                self.push_log(format!(
                                    "winner tersimpan: {:?} port {} SNI {}",
                                    w.transport,
                                    w.connect_port,
                                    if w.sni.is_empty() { "default" } else { &w.sni }
                                ));
                                if self.wizard_active {
                                    // Winner hanya berlaku di bawah Auto;
                                    // di wizard terapkan sekalian supaya
                                    // Tes berikutnya memakai kombinasi
                                    // yang lulus ini.
                                    self.settings.apply_diagnosis_winner(w);
                                    self.push_log(
                                        "wizard: kombinasi diagnosa diterapkan (transport Otomatis). Tekan Tes koneksi lagi."
                                            .into(),
                                    );
                                } else {
                                    self.settings.winner = Some(w);
                                }
                                self.persist_active_settings();
                            }
                            None => {
                                self.push_log("diagnosa: tidak ada kombinasi yang lulus".into())
                            }
                        }
                    }
                }
            }
            if !done {
                self.diag_rx = Some(rx);
            }
        }
        if let Some(core) = &mut self.core {
            if !core.is_running()
                && matches!(
                    self.state,
                    usque_logic::State::Connecting { .. } | usque_logic::State::Connected { .. }
                )
            {
                self.core = None;
                self.apply(Event::CoreDied("core berhenti tak terduga".into()));
                self.sync_system_proxy();
            }
        }
        if request_repaint {
            ctx.request_repaint();
        }
        // Fokus X11 sekali di awal: tanpa fokus, klik pertama pada
        // X hanya memfokuskan jendela XWayland di KWin dan klik
        // kedua baru menutup (gejala "harus 2x klik pertama kali").
        if self.backend == WindowBackend::X11 && !self.x11_focused {
            if let Ok(win) = crate::x11_hide::show(self.x11_window) {
                self.x11_window = Some(win);
                self.x11_focused = true;
            }
        }
        // Saat tersembunyi TIDAK ada repaint berkala (temuan m4):
        // swap buffer tiap frame me-remap jendela XWayland sesudah
        // unmap. Tray + thread pekerja membangunkan frame lewat
        // request_repaint (WakeTx / wake tray).
    }

    fn set_helper_status(&mut self, stage: String, message: String, log_on_change: bool) {
        let changed = self.helper_stage.as_deref() != Some(stage.as_str())
            || self.helper_message.as_deref() != Some(message.as_str());
        self.helper_stage = Some(stage);
        self.helper_message = Some(message);
        if changed && log_on_change {
            let stage = self.helper_stage.clone().unwrap_or_default();
            let message = self.helper_message.clone().unwrap_or_default();
            if message.trim().is_empty() {
                self.push_log(format!("helper[{stage}]"));
            } else {
                self.push_log(format!("helper[{stage}]: {message}"));
            }
        }
    }

    /// Terapkan pesan worker TUN ke state machine. Mengembalikan true
    /// bila channel TUN masih dipakai (sesi belum terminal).
    fn handle_tun_msg(&mut self, msg: TunMsg) -> bool {
        match msg {
            TunMsg::Progress { stage, message } => {
                self.set_helper_status(stage, message, true);
                true
            }
            TunMsg::Connected { stage, message } => {
                self.set_helper_status(stage, message, true);
                if matches!(
                    self.state,
                    usque_logic::State::Connecting { mode: Mode::Tun }
                ) {
                    self.apply(Event::CoreConnected {
                        since_unix: now_unix(),
                    });
                    self.push_log(
                        "TUN terhubung lewat helper; verifikasi WARP (trace langsung)…".into(),
                    );
                    // F14: route default sudah lewat TUN, trace langsung.
                    self.trace_rx = Some(fetch_trace_direct(self.wake_ctx()));
                }
                true
            }
            TunMsg::Failed { stage, detail } => {
                self.set_helper_status(stage.clone(), detail.clone(), true);
                if matches!(self.state, usque_logic::State::Disconnecting) {
                    // Start gagal bersamaan dengan disconnect pengguna:
                    // stop worker yang menyimpulkan (Stopped/CleanupFailed);
                    // channel jangan dibuang agar hasilnya tidak hilang.
                    return true;
                }
                if matches!(
                    self.state,
                    usque_logic::State::Connecting { mode: Mode::Tun }
                        | usque_logic::State::Connected {
                            mode: Mode::Tun,
                            ..
                        }
                ) {
                    let shown = if stage == "helper" {
                        detail.clone()
                    } else {
                        format!("[{stage}] {detail}")
                    };
                    self.apply(Event::HelperError(shown));
                }
                // Zero Trust: kegagalan handshake mencoba SNI
                // berikutnya di endpoint ZT yang sama (model
                // George: SNI bug dulu, SNI ZT fallback).
                self.last_connect_error = Some(detail.clone());
                if self.zt_advance_attempt(&detail) {
                    self.clear_tun_session();
                    self.connect_inner(false);
                    return false;
                }
                let classified = self.connect_failure_notice(&detail);
                if classified != detail {
                    self.push_log_warn(format!("connect gagal: {classified}"));
                }
                self.notice = Some(classified);
                self.clear_tun_session();
                false
            }
            TunMsg::Stopped => {
                self.set_helper_status(
                    "disconnected".into(),
                    "TUN berhenti; route/DNS dipulihkan helper".into(),
                    true,
                );
                self.push_log("stop selesai: helper mengonfirmasi TUN berhenti".into());
                if matches!(self.state, usque_logic::State::Disconnecting) {
                    self.apply(Event::CleanupOk);
                }
                self.trace = None;
                self.clear_tun_session();
                false
            }
            TunMsg::CleanupFailed { detail } => {
                self.set_helper_status("cleanup".into(), detail.clone(), true);
                match self.state {
                    usque_logic::State::Disconnecting => {
                        self.apply(Event::CleanupErr(detail.clone()));
                    }
                    usque_logic::State::Connecting { .. }
                    | usque_logic::State::Connected { .. } => {
                        self.apply(Event::Disconnect);
                        self.apply(Event::CleanupErr(detail.clone()));
                    }
                    _ => {}
                }
                self.notice = Some(format!("Cleanup TUN gagal: {detail}"));
                self.clear_tun_session();
                false
            }
            TunMsg::PollLost {
                stage,
                detail,
                helper_missing,
            } => {
                self.set_helper_status(stage.clone(), detail.clone(), true);
                if matches!(self.state, usque_logic::State::Disconnecting) {
                    // Polling kalah balapan dengan disconnect pengguna:
                    // biarkan stop worker menyimpulkan cleanup.
                    return true;
                }
                if matches!(
                    self.state,
                    usque_logic::State::Connected {
                        mode: Mode::Tun,
                        ..
                    }
                ) {
                    if helper_missing {
                        // Helper hilang di tengah TUN: status route/DNS
                        // tidak diketahui, bukan sekadar error connect.
                        self.apply(Event::Disconnect);
                        self.apply(Event::CleanupErr(format!(
                            "{detail} Status route/DNS tidak diketahui."
                        )));
                    } else {
                        let shown = if stage == "helper" {
                            detail.clone()
                        } else {
                            format!("[{stage}] {detail}")
                        };
                        self.apply(Event::HelperError(shown));
                    }
                    self.trace = None;
                    self.notice = Some(detail);
                }
                self.clear_tun_session();
                false
            }
            TunMsg::StartupConnected { stage, message } => {
                // Daemon persisten: TUN sudah jalan sebelum GUI dibuka.
                // Adopsi sesi itu (jangan start TUN kedua).
                self.mode = Mode::Tun;
                self.set_helper_status(stage, message, true);
                self.apply(Event::Connect(Mode::Tun));
                self.apply(Event::CoreConnected {
                    since_unix: now_unix(),
                });
                self.push_log(
                    "TUN sudah terhubung lewat helper; sesi yang berjalan diadopsi.".into(),
                );
                self.trace_rx = Some(fetch_trace_direct(self.wake_ctx()));
                true
            }
            TunMsg::StartupCleanupFailed { detail } => {
                self.mode = Mode::Tun;
                self.set_helper_status("cleanup".into(), detail.clone(), true);
                self.apply(Event::Connect(Mode::Tun));
                self.apply(Event::Disconnect);
                self.apply(Event::CleanupErr(detail.clone()));
                self.notice = Some(format!("Cleanup TUN sebelumnya belum tuntas: {detail}"));
                self.clear_tun_session();
                false
            }
            TunMsg::StopTimeoutStatus {
                session_gone,
                cleanup_failed,
                detail,
                unresponsive,
            } => {
                if !matches!(self.state, usque_logic::State::Disconnecting) {
                    return true;
                }
                if let Some(detail) = cleanup_failed {
                    self.apply(Event::CleanupErr(detail.clone()));
                    self.notice = Some(format!("Cleanup TUN gagal: {detail}"));
                    self.clear_tun_session();
                    return false;
                }
                if session_gone {
                    self.push_log_warn(format!(
                        "helper tidak mengonfirmasi berhenti dalam 20 detik; status helper menunjukkan tidak ada sesi TUN ({detail}) — state lokal dipaksa Terputus"
                    ));
                    self.apply(Event::CleanupOk);
                    self.trace = None;
                    self.clear_tun_session();
                    return false;
                }
                if unresponsive {
                    self.force_stop_available = true;
                    self.push_log_warn(format!(
                        "timeout disconnect: helper tidak menjawab status ({detail}); tombol Paksa berhenti tersedia"
                    ));
                    return true;
                }
                let elapsed = self
                    .disconnect_started
                    .map(|t| t.elapsed())
                    .unwrap_or_default();
                if elapsed >= Duration::from_secs(30) && !self.force_stop_available {
                    self.force_stop_available = true;
                    self.push_log(format!(
                        "timeout disconnect: helper masih sibuk sesudah stop ulang ({detail}); tombol Paksa berhenti tersedia"
                    ));
                } else {
                    self.push_log(format!(
                        "timeout disconnect: balasan status helper: {detail}; menunggu lagi"
                    ));
                }
                true
            }
            TunMsg::ForceStopResult { outcome } => {
                self.force_stop_in_flight = false;
                if !matches!(self.state, usque_logic::State::Disconnecting) {
                    return true;
                }
                match outcome {
                    ForceStopOutcome::Gone { detail } => {
                        self.push_log(format!(
                            "paksa berhenti: helper mengonfirmasi TUN berhenti ({detail})"
                        ));
                        self.apply(Event::CleanupOk);
                        self.trace = None;
                        self.clear_tun_session();
                        false
                    }
                    ForceStopOutcome::CleanupFailed { detail } => {
                        self.push_log_warn(format!("paksa berhenti: cleanup gagal ({detail})"));
                        self.apply(Event::CleanupErr(detail.clone()));
                        self.notice = Some(format!("Cleanup TUN gagal: {detail}"));
                        self.clear_tun_session();
                        false
                    }
                    ForceStopOutcome::Busy { detail } => {
                        self.push_log(format!(
                            "paksa berhenti: helper masih sibuk ({detail}); tombol tetap tersedia"
                        ));
                        true
                    }
                    ForceStopOutcome::Unresponsive { detail } => {
                        let msg = format!(
                            "Helper TUN tidak responsif ({detail}). Restart helper: \
                             sudo systemctl restart usque-helper, lalu periksa \
                             route/DNS sebelum connect lagi."
                        );
                        self.push_log_warn(format!("paksa berhenti: {msg}"));
                        self.apply(Event::HelperError(msg.clone()));
                        self.notice = Some(msg);
                        self.trace = None;
                        self.clear_tun_session();
                        false
                    }
                }
            }
            TunMsg::StartupIdle => {
                self.clear_tun_session();
                false
            }
        }
    }

    /// Trace F14 gagal: proxy cukup menghentikan core; TUN wajib
    /// cleanup route/DNS lewat helper agar tidak bocor.
    fn on_trace_failed(&mut self, detail: String) {
        let tun = self.active_mode() == Mode::Tun && self.tun_tx.is_some();
        // Zero Trust mode Proxy: kegagalan handshake mencoba SNI
        // berikutnya sebelum menyerah.
        if !tun {
            let probe = self
                .last_connect_error
                .clone()
                .unwrap_or_else(|| detail.clone());
            if self.zt_advance_attempt(&probe) {
                self.apply(Event::TraceFailed(detail.clone()));
                self.disconnect_core_only();
                self.sync_system_proxy();
                self.connect_inner(false);
                return;
            }
            if self
                .store
                .active_account()
                .map(|a| a.kind == AccountKind::ZeroTrust)
                .unwrap_or(false)
                && is_handshake_failure(&probe)
            {
                self.notice = Some(self.connect_failure_notice(&probe));
            }
        }
        self.apply(Event::TraceFailed(detail.clone()));
        if tun {
            self.notice = Some(format!(
                "Verifikasi WARP gagal ({detail}); TUN dihentikan dan dibersihkan."
            ));
            self.trace = None;
            self.apply(Event::Disconnect);
            self.begin_tun_stop();
        } else {
            self.disconnect_core_only();
            self.sync_system_proxy();
        }
    }

    /// Paksa berhenti: kirim stop_tun + status sekali lagi; hasil
    /// menentukan Disconnected / CleanupFailed / tetap Disconnecting
    /// (helper sibuk) / Error (helper tidak responsif).
    fn force_stop(&mut self) {
        if !matches!(self.state, usque_logic::State::Disconnecting) || self.force_stop_in_flight {
            return;
        }
        self.force_stop_in_flight = true;
        self.push_log("paksa berhenti: mengirim stop_tun + status ke helper…".into());
        if let Some(tx) = self.tun_tx.clone() {
            std::thread::spawn(move || {
                let client = HelperClient::from_env();
                let outcome = match client.stop_tun() {
                    Ok(resp) => match map_helper_state(&resp) {
                        HelperOutcome::Disconnected { .. } => ForceStopOutcome::Gone {
                            detail: "helper disconnected".into(),
                        },
                        HelperOutcome::Error { stage, detail } => ForceStopOutcome::Gone {
                            detail: format!("[{stage}] {detail}"),
                        },
                        HelperOutcome::CleanupFailed { detail } => {
                            ForceStopOutcome::CleanupFailed { detail }
                        }
                        HelperOutcome::Connected { .. } => ForceStopOutcome::Busy {
                            detail: "helper masih connected".into(),
                        },
                        HelperOutcome::InProgress { stage, .. } => ForceStopOutcome::Busy {
                            detail: format!("helper sibuk: {stage}"),
                        },
                    },
                    Err(stop_err) => match client.status() {
                        Ok(resp) => match map_helper_state(&resp) {
                            HelperOutcome::Disconnected { .. } => ForceStopOutcome::Gone {
                                detail: "helper disconnected".into(),
                            },
                            HelperOutcome::Error { stage, detail } => ForceStopOutcome::Gone {
                                detail: format!("[{stage}] {detail}"),
                            },
                            HelperOutcome::CleanupFailed { detail } => {
                                ForceStopOutcome::CleanupFailed { detail }
                            }
                            HelperOutcome::Connected { .. } => ForceStopOutcome::Busy {
                                detail: "helper masih connected".into(),
                            },
                            HelperOutcome::InProgress { stage, .. } => ForceStopOutcome::Busy {
                                detail: format!("helper sibuk: {stage}"),
                            },
                        },
                        Err(_) => ForceStopOutcome::Unresponsive {
                            detail: stop_err.user_message(),
                        },
                    },
                };
                tx.send(TunMsg::ForceStopResult { outcome });
            });
        }
    }

    fn disconnect_core_only(&mut self) {
        if let Some(mut core) = self.core.take() {
            core.stop();
        }
        self.core_rx = None;
    }
}

/// Tidur yang bisa diinterupsi flag stop. Mengembalikan true bila stop.
fn wait_or_stop(stop: &AtomicBool, dur: Duration) -> bool {
    let deadline = std::time::Instant::now() + dur;
    while std::time::Instant::now() < deadline {
        if stop.load(Ordering::SeqCst) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    stop.load(Ordering::SeqCst)
}

/// Worker TUN: start_tun, tunggu connected bila helper asinkron, lalu
/// polling status tiap ±2 detik selama Connected. Berhenti saat flag
/// stop diset (disconnect) atau TUN hilang.
/// Worker sinkronisasi startup: satu kali status ke helper.
/// Connected → adopsi + polling; InProgress → tunggu connected;
/// CleanupFailed → laporkan; selain itu sesi dibersihkan diam-diam.
/// Jaringan fisik ada? Default route bukan lewat usque0 di
/// /proc/net/route. Gagal baca = anggap ada (jangan menunda
/// reconnect karena file tidak terbaca).
fn physical_network_up() -> bool {
    match std::fs::read_to_string("/proc/net/route") {
        Ok(text) => has_physical_default_route(&text, "usque0"),
        Err(_) => true,
    }
}

/// Thread probe watchdog (F26): trace berkala + sampler trafik
/// TUN 1 detik. Angka mengikuti sensitivitas: Santai trace 10
/// detik timeout 5 detik + veto trafik + stall 10 detik dengan
/// trace konfirmasi; Cepat angka lama v0.1.4. Hanya kejadian
/// berarti yang dikirim ke GUI (trace gagal, jaringan fisik
/// berubah, pulih sesudah gagal) agar jendela tersembunyi tidak
/// dibangunkan repaint berkala (temuan m4). Selama siklus
/// reconnect (`cycle`) thread hanya mengirim Tick 1 detik untuk
/// timer backoff/deadline GUI.
fn watchdog_worker(
    tx: WakeTx<WatchdogMsg>,
    stop: Arc<AtomicBool>,
    cycle: Arc<AtomicBool>,
    mode: Mode,
    proxy_type: ProxyType,
    proxy_port: u16,
    sensitivity: Sensitivity,
) {
    let params = sensitivity.params();
    let started = Instant::now();
    let mut last_probe: Option<Instant> = None;
    let mut last_tick = Instant::now();
    let mut last_physical: Option<bool> = None;
    let mut fail_streak_sent: u32 = 0;
    let mut samples: Vec<TrafficSample> = Vec::new();
    let mut last_sample = Instant::now() - Duration::from_secs(1);
    // Pengamatan trafik terakhir (TUN); Proxy selalu default.
    let mut obs = TrafficObservation::default();
    loop {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        if cycle.load(Ordering::SeqCst) {
            if last_tick.elapsed() >= Duration::from_secs(1) {
                last_tick = Instant::now();
                tx.send(WatchdogMsg::Tick);
            }
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        // Sampler trafik TUN 1 detik: veto rx rata-rata, durasi
        // stall, macet keras. Riwayat 20 detik cukup untuk
        // jendela veto 10 detik + macet keras 15 detik.
        if mode == Mode::Tun && last_sample.elapsed() >= Duration::from_secs(1) {
            last_sample = Instant::now();
            if let Some(mut sample) = read_tun_traffic_sample() {
                sample.at_ms = started.elapsed().as_millis() as u64;
                samples.push(sample);
                samples.retain(|s| sample.at_ms.saturating_sub(s.at_ms) <= 20_000);
                obs = TrafficObservation {
                    rx_avg_bps: rx_avg_bps(&samples, VETO_WINDOW_SECS),
                    stall_secs: stall_duration_secs(&samples),
                    hard_stall: is_hard_stall(&samples),
                };
            }
        }
        let probe_due = last_probe
            .map(|t| t.elapsed() >= Duration::from_secs(params.health_interval_secs))
            .unwrap_or(true);
        // Jalur stall: stall mencapai jendela sensitivitas memicu
        // trace saat itu juga (konfirmasi berjarak
        // stall_confirm_gap_secs), tidak menunggu siklus berkala.
        let stall_probe = obs.stall_secs >= params.stall_window_secs
            && last_probe
                .map(|t| t.elapsed() >= Duration::from_secs(params.stall_confirm_gap_secs))
                .unwrap_or(true);
        if !probe_due && !stall_probe {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        last_probe = Some(Instant::now());
        let physical_up = physical_network_up();
        let physical_changed = last_physical != Some(physical_up);
        last_physical = Some(physical_up);
        if !physical_up {
            if physical_changed || fail_streak_sent > 0 {
                tx.send(WatchdogMsg::Health {
                    ok: false,
                    obs: TrafficObservation::default(),
                    physical_up: false,
                    latency_ms: None,
                    detail: "jaringan fisik hilang".into(),
                });
            }
            continue;
        }
        let trace_started = Instant::now();
        let result = match mode {
            Mode::Tun => trace_direct_once(Duration::from_secs(params.trace_timeout_secs)),
            Mode::Proxy => trace_via_proxy_once(
                proxy_type,
                proxy_port,
                Duration::from_secs(params.trace_timeout_secs),
            ),
        };
        let latency_ms = trace_started.elapsed().as_millis() as u64;
        let (ok, detail) = match result {
            Ok(info) if info.warp.is_warp() => (true, String::new()),
            Ok(info) => (
                false,
                format!(
                    "trace warp tidak aktif (egress {})",
                    info.ip.as_deref().unwrap_or("?")
                ),
            ),
            Err(e) => (false, e),
        };
        if ok {
            if fail_streak_sent > 0 || physical_changed {
                tx.send(WatchdogMsg::Health {
                    ok: true,
                    obs,
                    physical_up: true,
                    latency_ms: Some(latency_ms),
                    detail: String::new(),
                });
            }
            fail_streak_sent = 0;
        } else {
            fail_streak_sent += 1;
            tx.send(WatchdogMsg::Health {
                ok: false,
                obs,
                physical_up: true,
                latency_ms: Some(latency_ms),
                detail,
            });
        }
    }
}

/// Watcher handoff token callback (F25/m8): polling zt-token.txt
/// tiap 300 ms hanya selama sesi menunggu; token valid bentuknya
/// diteruskan ke GUI dan file dihapus. Lewat TTL sesi -> Expired.
fn zt_watch_worker(tx: WakeTx<ZtWatchMsg>, stop: Arc<AtomicBool>) {
    let started = Instant::now();
    let ttl = Duration::from_secs(usque_logic::ZT_SESSION_TTL_SECS);
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        if started.elapsed() > ttl {
            tx.send(ZtWatchMsg::Expired);
            return;
        }
        if let Ok(text) = std::fs::read_to_string(paths::zt_token_path()) {
            let token = text.trim().to_string();
            let _ = std::fs::remove_file(paths::zt_token_path());
            if validate_jwt(&token).is_ok() {
                tx.send(ZtWatchMsg::Token(token));
                return;
            }
            // Isi file bukan JWT valid: buang diam-diam, lanjut menunggu.
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

fn tun_startup_sync_worker(tx: WakeTx<TunMsg>, stop: Arc<AtomicBool>) {
    let client = HelperClient::from_env();
    match client.status() {
        Ok(resp) => match map_helper_state(&resp) {
            HelperOutcome::Connected { stage, message } => {
                tx.send(TunMsg::StartupConnected { stage, message });
                tun_poll_loop(&client, &tx, &stop);
            }
            HelperOutcome::InProgress { .. } => {
                // TUN sedang starting/stopping saat GUI dibuka:
                // perlakukan sebagai sesi berjalan yang diadopsi.
                tx.send(TunMsg::StartupConnected {
                    stage: "startup".into(),
                    message: "helper sedang memproses TUN; menunggu status akhir…".into(),
                });
                if tun_wait_connected(&client, &tx, &stop) {
                    tun_poll_loop(&client, &tx, &stop);
                }
            }
            HelperOutcome::CleanupFailed { detail } => {
                tx.send(TunMsg::StartupCleanupFailed { detail });
            }
            HelperOutcome::Error { stage, detail } => {
                tx.send(TunMsg::StartupCleanupFailed {
                    detail: format!("[{stage}] {detail}"),
                });
            }
            HelperOutcome::Disconnected { .. } => {
                tx.send(TunMsg::StartupIdle);
            }
        },
        Err(_) => {
            // Helper tidak ada/tidak menjawab saat startup bukan
            // error pengguna; mode TUN akan melaporkannya saat dipakai.
            tx.send(TunMsg::StartupIdle);
        }
    }
}

fn tun_worker(params: StartTunParams, tx: WakeTx<TunMsg>, stop: Arc<AtomicBool>) {
    let client = HelperClient::from_env();
    let connected = match client.start_tun(&params) {
        Ok(resp) => match map_helper_state(&resp) {
            HelperOutcome::Connected { stage, message } => {
                tx.send(TunMsg::Connected { stage, message });
                true
            }
            HelperOutcome::InProgress { stage, message } => {
                tx.send(TunMsg::Progress { stage, message });
                tun_wait_connected(&client, &tx, &stop)
            }
            HelperOutcome::Error { stage, detail } => {
                tx.send(TunMsg::Failed { stage, detail });
                false
            }
            HelperOutcome::CleanupFailed { detail } => {
                tx.send(TunMsg::CleanupFailed { detail });
                false
            }
            HelperOutcome::Disconnected { stage, message } => {
                tx.send(TunMsg::Failed {
                    stage,
                    detail: if message.trim().is_empty() {
                        "helper berhenti sebelum TUN terhubung".into()
                    } else {
                        message
                    },
                });
                false
            }
        },
        Err(e) => {
            tx.send(TunMsg::Failed {
                stage: e.stage().to_string(),
                detail: e.user_message(),
            });
            false
        }
    };
    if !connected {
        return;
    }
    if stop.load(Ordering::SeqCst) {
        // Pengguna disconnect saat start berjalan: pastikan TUN yang
        // baru jadi tetap dibersihkan (stop thread GUI juga berjalan).
        let _ = client.stop_tun();
        return;
    }
    tun_poll_loop(&client, &tx, &stop);
}

/// Helper menjawab starting: poll status sampai connected/error.
/// Batas 120 detik: start asinkron helper mencakup prompt polkit yang
/// dijawab manusia + handshake MASQUE di jaringan lambat.
fn tun_wait_connected(client: &HelperClient, tx: &WakeTx<TunMsg>, stop: &AtomicBool) -> bool {
    let mut failures = 0u32;
    let mut last_progress: Option<(String, String)> = None;
    for _ in 0..120 {
        if wait_or_stop(stop, Duration::from_secs(1)) {
            let _ = client.stop_tun();
            return false;
        }
        match client.status() {
            Ok(resp) => match map_helper_state(&resp) {
                HelperOutcome::Connected { stage, message } => {
                    tx.send(TunMsg::Connected { stage, message });
                    return true;
                }
                HelperOutcome::InProgress { stage, message } => {
                    failures = 0;
                    if last_progress.as_ref() != Some(&(stage.clone(), message.clone())) {
                        last_progress = Some((stage.clone(), message.clone()));
                        tx.send(TunMsg::Progress { stage, message });
                    }
                }
                HelperOutcome::Error { stage, detail } => {
                    tx.send(TunMsg::Failed { stage, detail });
                    return false;
                }
                HelperOutcome::CleanupFailed { detail } => {
                    tx.send(TunMsg::CleanupFailed { detail });
                    return false;
                }
                HelperOutcome::Disconnected { stage, message } => {
                    tx.send(TunMsg::Failed {
                        stage,
                        detail: if message.trim().is_empty() {
                            "helper berhenti sebelum TUN terhubung".into()
                        } else {
                            message
                        },
                    });
                    return false;
                }
            },
            Err(e) => {
                failures += 1;
                if failures >= 3 {
                    tx.send(TunMsg::Failed {
                        stage: e.stage().to_string(),
                        detail: e.user_message(),
                    });
                    return false;
                }
            }
        }
    }
    let _ = client.stop_tun();
    tx.send(TunMsg::Failed {
        stage: "helper".into(),
        detail: "helper tidak mencapai status connected dalam 120 detik; TUN dibatalkan".into(),
    });
    false
}

/// Polling status helper selama Connected{Tun}. TUN yang hilang
/// (error/disconnected/helper mati) dilaporkan jujur lewat PollLost.
fn tun_poll_loop(client: &HelperClient, tx: &WakeTx<TunMsg>, stop: &AtomicBool) {
    let mut failures = 0u32;
    // Progress hanya dikirim saat berubah: GUI tersembunyi tidak
    // dibangunkan tiap 2 detik untuk status yang sama (temuan m4).
    let mut last_progress: Option<(String, String)> = None;
    loop {
        if wait_or_stop(stop, Duration::from_secs(2)) {
            return;
        }
        match client.status() {
            Ok(resp) => match map_helper_state(&resp) {
                HelperOutcome::Connected { stage, message }
                | HelperOutcome::InProgress { stage, message } => {
                    failures = 0;
                    if last_progress.as_ref() != Some(&(stage.clone(), message.clone())) {
                        last_progress = Some((stage.clone(), message.clone()));
                        tx.send(TunMsg::Progress { stage, message });
                    }
                }
                HelperOutcome::Error { stage, detail } => {
                    tx.send(TunMsg::PollLost {
                        stage,
                        detail,
                        helper_missing: false,
                    });
                    return;
                }
                HelperOutcome::Disconnected { stage, message } => {
                    tx.send(TunMsg::PollLost {
                        stage,
                        detail: if message.trim().is_empty() {
                            "core TUN berhenti (helper melaporkan disconnected)".into()
                        } else {
                            message
                        },
                        helper_missing: false,
                    });
                    return;
                }
                HelperOutcome::CleanupFailed { detail } => {
                    tx.send(TunMsg::CleanupFailed { detail });
                    return;
                }
            },
            Err(e) => {
                failures += 1;
                if failures >= 3 {
                    tx.send(TunMsg::PollLost {
                        stage: e.stage().to_string(),
                        detail: e.user_message(),
                        helper_missing: e.is_missing(),
                    });
                    return;
                }
                tx.send(TunMsg::Progress {
                    stage: "helper".into(),
                    message: format!(
                        "cek status helper gagal ({failures}/3): {}",
                        e.user_message()
                    ),
                });
            }
        }
    }
}

/// Worker stop: stop_tun lalu konfirmasi cleanup. Stop yang tidak
/// terkonfirmasi bersih dilaporkan sebagai CleanupFailed, bukan
/// Disconnected palsu.
fn tun_stop_worker(tx: WakeTx<TunMsg>) {
    let client = HelperClient::from_env();
    let msg = match client.stop_tun() {
        Ok(resp) => match map_helper_state(&resp) {
            HelperOutcome::Disconnected { .. } => TunMsg::Stopped,
            HelperOutcome::CleanupFailed { detail } => TunMsg::CleanupFailed { detail },
            HelperOutcome::Error { stage, detail } => TunMsg::CleanupFailed {
                detail: format!("[{stage}] {detail}"),
            },
            HelperOutcome::Connected { .. } => TunMsg::CleanupFailed {
                detail: "helper masih melaporkan TUN connected setelah stop_tun".into(),
            },
            HelperOutcome::InProgress { .. } => tun_wait_stopped(&client),
        },
        Err(e) => {
            if e.is_missing() {
                TunMsg::CleanupFailed {
                    detail: format!("{} Status route/DNS tidak diketahui.", e.user_message()),
                }
            } else {
                // Socket tidak menjawab: bukan cleanup gagal, melainkan
                // helper tidak responsif — jalur timeout/paksa berhenti
                // yang menyimpulkan.
                TunMsg::StopTimeoutStatus {
                    session_gone: false,
                    cleanup_failed: None,
                    detail: e.user_message(),
                    unresponsive: true,
                }
            }
        }
    };
    tx.send(msg);
}

fn tun_wait_stopped(client: &HelperClient) -> TunMsg {
    for _ in 0..10 {
        std::thread::sleep(Duration::from_secs(1));
        match client.status() {
            Ok(resp) => match map_helper_state(&resp) {
                HelperOutcome::Disconnected { .. } => return TunMsg::Stopped,
                HelperOutcome::CleanupFailed { detail } => {
                    return TunMsg::CleanupFailed { detail };
                }
                HelperOutcome::Error { stage, detail } => {
                    return TunMsg::CleanupFailed {
                        detail: format!("[{stage}] {detail}"),
                    };
                }
                _ => {}
            },
            Err(e) => {
                return TunMsg::CleanupFailed {
                    detail: e.user_message(),
                };
            }
        }
    }
    TunMsg::CleanupFailed {
        detail: "helper tidak mengonfirmasi TUN berhenti dalam 10 detik".into(),
    }
}

/// Baca counter byte interface TUN dari sysfs (F23). None bila
/// interface belum ada / counter tidak terbaca.
fn read_tun_traffic_sample() -> Option<TrafficSample> {
    let rx: u64 = std::fs::read_to_string("/sys/class/net/usque0/statistics/rx_bytes")
        .ok()?
        .trim()
        .parse()
        .ok()?;
    let tx: u64 = std::fs::read_to_string("/sys/class/net/usque0/statistics/tx_bytes")
        .ok()?
        .trim()
        .parse()
        .ok()?;
    Some(TrafficSample {
        rx_bytes: rx,
        tx_bytes: tx,
        at_ms: now_unix_ms(),
    })
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Gambar sparkline laju (unduh hijau, unggah biru) dengan Painter.
fn draw_sparkline(ui: &mut egui::Ui, history: &RateHistory) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width().min(420.0), 48.0),
        egui::Sense::hover(),
    );
    let painter = ui.painter_at(rect);
    painter.rect_stroke(
        rect,
        4.0,
        ui.visuals().widgets.noninteractive.bg_stroke,
        egui::StrokeKind::Inside,
    );
    let max = history.max_bps();
    let draw_series = |values: &[f64], color: egui::Color32| {
        if values.len() < 2 {
            return;
        }
        let points: Vec<egui::Pos2> = values
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let x = rect.left() + (i as f32 / (values.len() - 1) as f32) * rect.width();
                let y = rect.bottom() - ((*v / max) as f32) * (rect.height() - 4.0) - 2.0;
                egui::pos2(x, y)
            })
            .collect();
        painter.add(egui::Shape::line(points, egui::Stroke::new(1.5_f32, color)));
    };
    draw_series(history.down(), egui::Color32::from_rgb(46, 204, 113));
    draw_series(history.up(), egui::Color32::from_rgb(52, 152, 219));
}

fn attempt_passes(
    attempt: &usque_logic::Attempt,
    local_port: u16,
    config_path: &std::path::Path,
) -> Result<bool, String> {
    let args = build_attempt_socks_args(attempt, local_port);
    // Thread diagnosa sinkron menunggu receiver-nya sendiri;
    // wake GUI dilakukan pengirim DiagMsg, bukan core percobaan.
    let (mut proc, rx) = CoreProc::spawn(
        &paths::core_binary(),
        &config_path.to_path_buf(),
        &args,
        None,
    )?;
    // Core connect secara lazy: tanpa outbound activity tunnel tidak
    // pernah terbentuk dan event connected tidak pernah datang. Cek
    // trace lewat SOCKS percobaan ini adalah pemicunya; lulus hanya
    // bila trace membuktikan warp aktif.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut passed = false;
    let mut next_trace = std::time::Instant::now();
    while std::time::Instant::now() < deadline {
        match rx.recv_timeout(std::time::Duration::from_millis(200)) {
            Ok(CoreMsg::Line(line)) => {
                if let Some(ev) = parse_status_line(&line) {
                    if ev.kind() == StatusKind::Error {
                        break;
                    }
                }
            }
            Ok(CoreMsg::Exited) => break,
            Err(_) => {}
        }
        if std::time::Instant::now() >= next_trace {
            next_trace = std::time::Instant::now() + std::time::Duration::from_secs(2);
            if let Ok(info) = trace_via_socks_once(local_port, std::time::Duration::from_secs(6)) {
                if info.warp.is_warp() {
                    passed = true;
                    break;
                }
            }
        }
    }
    proc.stop();
    Ok(passed)
}

#[cfg(unix)]
fn set_config_permissions(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    if let Some(parent) = path.parent() {
        set_dir_permissions(parent);
    }
}

#[cfg(not(unix))]
fn set_config_permissions(_path: &std::path::Path) {}

#[cfg(unix)]
fn set_dir_permissions(dir: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    // Folder accounts/ di atas folder akun juga 0700.
    if let Some(parent) = dir.parent() {
        let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
    }
}

#[cfg(not(unix))]
fn set_dir_permissions(_dir: &std::path::Path) {}

impl eframe::App for UsqueApp {
    /// Keluar proses: sesi callback + file token/state dibersihkan,
    /// lock GUI dilepas (handler berikutnya membuka GUI baru).
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.cancel_zt_session();
        zt_handler::remove_gui_lock();
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.egui_ctx.is_none() {
            self.egui_ctx = Some(ctx.clone());
        }
        if !self.startup_synced {
            self.startup_synced = true;
            if let Some(tray) = &self.tray {
                tray.set_wake_context(ctx.clone());
            }
            self.sync_tray_profiles();
            if let Some(guard) = &self.instance_guard {
                guard.set_wake_context(ctx.clone());
            }
            // F27: cek update otomatis hanya bila user mengaktifkan
            // (bawaan mati); hanya memeriksa + memberi tahu.
            if self.store.check_updates_on_start && !self.update_auto_checked {
                self.update_auto_checked = true;
                self.start_update_check(false);
            }
            self.begin_startup_sync();
            // Backup proxy sistem tertinggal dari sesi yang mati
            // sebelum restore wajib dipulihkan sekarang.
            match self.system_proxy.restore_stale_on_startup(&self.state) {
                Ok(true) => {
                    self.push_log("proxy sistem dipulihkan dari backup sesi sebelumnya".into());
                }
                Ok(false) => {}
                Err(e) => self.notice = Some(e),
            }
        }
        self.poll_channels(ctx);
        self.poll_watchdog();
        self.poll_zt(ctx);
        self.poll_traffic();
        self.handle_tray(ctx);
        // Tick berkala hanya saat jendela terlihat dan ada pekerjaan
        // polling tampilan (trafik/latensi/status). Saat tersembunyi
        // GUI murni event-driven (temuan m4).
        let work_pending = self.tun_tx.is_some()
            || self.core.is_some()
            || self.register_rx.is_some()
            || self.diag_rx.is_some()
            || self.wizard_install_rx.is_some()
            || self.update_rx.is_some()
            || self.update_pending_prepared.is_some()
            || self.uninstall_rx.is_some()
            || self.quit_pending
            || self.uninstall_pending
            || matches!(
                self.state,
                usque_logic::State::Connecting { .. }
                    | usque_logic::State::Connected { .. }
                    | usque_logic::State::Disconnecting
            );
        if should_tick_periodic(self.window_hidden, work_pending) {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        if self.wizard_active {
            egui::CentralPanel::default().show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        // Konten wizard dibatasi lebar maksimum dan
                        // di-center: tidak terpotong, tidak melar
                        // aneh di jendela lebar (temuan m4).
                        let width = ui.available_width().min(680.0);
                        let pad = ((ui.available_width() - width) / 2.0).max(0.0);
                        ui.horizontal(|ui| {
                            ui.add_space(pad);
                            ui.vertical(|ui| {
                                ui.set_max_width(width);
                                self.ui_notices(ui);
                                self.ui_wizard(ui);
                            });
                        });
                    });
            });
            return;
        }
        egui::SidePanel::left("nav")
            .resizable(false)
            .show(ctx, |ui| {
                ui.heading("Usque");
                ui.label("WARP via MASQUE");
                ui.separator();
                ui.selectable_value(&mut self.screen, Screen::Home, "Beranda");
                ui.selectable_value(&mut self.screen, Screen::Proxy, "Proxy");
                ui.selectable_value(&mut self.screen, Screen::Accounts, "Akun & Profil");
                ui.selectable_value(&mut self.screen, Screen::Settings, "Pengaturan");
                ui.selectable_value(&mut self.screen, Screen::Diagnostics, "Diagnostik");
                ui.selectable_value(&mut self.screen, Screen::About, "Tentang");
                ui.separator();
                ui.label(self.state.label_id());
            });
        egui::CentralPanel::default().show(ctx, |ui| {
            self.ui_notices(ui);
            // Semua layar bisa di-scroll vertikal bila isi melebihi
            // jendela (temuan m4: teks/tombol terpotong).
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| match self.screen {
                    Screen::Home => self.ui_home(ui),
                    Screen::Proxy => self.ui_proxy(ui),
                    Screen::Accounts => self.ui_accounts(ui),
                    Screen::Settings => self.ui_settings(ui),
                    Screen::Diagnostics => self.ui_diagnostics(ui),
                    Screen::About => self.ui_about(ui),
                });
        });
    }
}

impl UsqueApp {
    /// Banner notice + pemberitahuan lisensi kuning (temuan m4).
    /// Teks membungkus (tidak terpotong) di semua lebar jendela.
    fn ui_notices(&mut self, ui: &mut egui::Ui) {
        if let Some(notice) = self.notice.clone() {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.label(notice);
                if ui.button("Tutup").clicked() {
                    self.notice = None;
                }
            });
            ui.add_space(6.0);
        }
        if let Some(ln) = self.license_notice.clone() {
            egui::Frame::group(ui.style())
                .fill(egui::Color32::from_rgb(120, 95, 20))
                .show(ui, |ui| {
                    ui.strong(ln.title);
                    ui.label(ln.body);
                    if ui.button("Tutup").clicked() {
                        // Kegagalan identik tidak dimunculkan lagi sesi ini.
                        self.license_dismissed.insert(format!("{:?}", ln.kind));
                        self.license_notice = None;
                    }
                });
            ui.add_space(6.0);
        }
    }

    /// Wizard first-run (F21): empat langkah Register → Mode &
    /// Helper → Pengaturan → Tes. Keputusan boleh-lanjut murni dari
    /// usque_logic::wizard::can_advance atas fakta saat ini.
    fn ui_wizard(&mut self, ui: &mut egui::Ui) {
        // Kepala ringkas di semua langkah: nama + non-afiliasi.
        ui.horizontal(|ui| {
            ui.strong("Usque");
            ui.label("— aplikasi tidak berafiliasi dengan Cloudflare.");
        });
        ui.separator();
        // Progres: langkah x dari 6 + petunjuk berikutnya.
        ui.label(format!(
            "Langkah {} dari {} — {}",
            self.wizard_step.number(),
            WizardStep::total(),
            self.wizard_step.label_id()
        ));
        ui.add(
            egui::ProgressBar::new(self.wizard_step.number() as f32 / WizardStep::total() as f32)
                .show_percentage(),
        );
        if let Some(next) = self.wizard_step.next_label_id() {
            ui.label(format!("Berikutnya: {next}"));
        }
        ui.horizontal_wrapped(|ui| {
            for step in WizardStep::order() {
                let current = step == self.wizard_step;
                let done = step.number() < self.wizard_step.number();
                let mark = if done { "✓" } else { "•" };
                let text = format!("{mark} {}", step.label_id());
                if current {
                    ui.strong(text);
                } else {
                    ui.label(text);
                }
            }
        });
        ui.separator();
        ui.add_space(8.0);

        match self.wizard_step {
            WizardStep::Intro => self.ui_wizard_intro(ui),
            WizardStep::Permissions => self.ui_wizard_permissions(ui),
            WizardStep::Terms => self.ui_wizard_terms(ui),
            WizardStep::Identity => self.ui_wizard_identity(ui),
            WizardStep::Settings => self.ui_wizard_settings(ui),
            WizardStep::Test => self.ui_wizard_test(ui),
            WizardStep::Done => {}
        }

        ui.add_space(16.0);
        ui.separator();
        let facts = self.wizard_facts();
        let can_next = can_advance(self.wizard_step, &facts);
        ui.horizontal(|ui| {
            if let Some(prev) = prev_step(self.wizard_step) {
                if ui.button("← Kembali").clicked() {
                    self.wizard_goto(prev);
                }
            }
            if ui.button("Lewati wizard").clicked() {
                self.wizard_skip_all();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let last = self.wizard_step == WizardStep::Test;
                let label = if last {
                    "Selesai"
                } else if self.wizard_step == WizardStep::Permissions
                    && self.mode == Mode::Tun
                    && !facts.helper_available
                {
                    "Berikan izin & lanjut"
                } else {
                    "Lanjut →"
                };
                if ui.add_enabled(can_next, egui::Button::new(label)).clicked() {
                    if last {
                        self.wizard_finish();
                    } else if let Some(next) = next_step(self.wizard_step, &facts) {
                        if self.wizard_step == WizardStep::Settings {
                            self.persist_active_settings();
                        }
                        self.wizard_goto(next);
                    }
                }
                if !can_next {
                    ui.label(match self.wizard_step {
                        WizardStep::Permissions => {
                            "Berikan izin helper, atau beralih ke Proxy untuk lanjut."
                        }
                        WizardStep::Terms => "Centang persetujuan untuk lanjut.",
                        WizardStep::Identity => "Selesaikan identitas WARP untuk lanjut.",
                        WizardStep::Settings => "Perbaiki pengaturan yang tidak valid.",
                        WizardStep::Test => "Tes harus lolos, atau tekan Lewati tes.",
                        _ => "",
                    });
                }
            });
        });
        ui.add_space(8.0);
        ui.label("Log:");
        egui::ScrollArea::vertical()
            .max_height(140.0)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for line in self.log.iter().rev().take(30).rev().map(|e| e.render()) {
                    ui.label(line);
                }
            });
    }

    fn ui_wizard_intro(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.heading("Usque");
            ui.label("WARP via MASQUE — internet lewat tunnel Cloudflare WARP dengan SNI bug kuota aplikasi.");
            ui.add_space(8.0);
            ui.label("Aplikasi ini adalah klien pihak ketiga dan tidak berafiliasi dengan Cloudflare, Inc. WARP dan Cloudflare adalah merek dagang pemiliknya masing-masing.");
            ui.add_space(8.0);
            ui.label("Wizard ini memandu enam langkah: izin, ketentuan, identitas WARP, pengaturan koneksi, dan tes. Kamu bisa berhenti di tengah dan melanjutkannya nanti dari langkah yang sama.");
        });
    }

    fn ui_wizard_permissions(&mut self, ui: &mut egui::Ui) {
        ui.heading("Izin");
        ui.label("Pilih cara Usque menangani trafikmu. Pilihan ini menentukan izin yang diminta:");
        ui.add_space(6.0);
        ui.radio_value(&mut self.mode, Mode::Proxy, "Proxy — izin tidak diperlukan");
        ui.label(
            "Tanpa install apa pun. Hanya aplikasi yang diarahkan ke proxy lokal yang lewat WARP.",
        );
        ui.add_space(6.0);
        ui.radio_value(
            &mut self.mode,
            Mode::Tun,
            "VPN (TUN) — butuh izin helper sekali",
        );
        ui.label("Semua trafik perangkat lewat WARP termasuk UDP. Untuk itu Usque memasang daemon helper root yang mengatur route dan DNS saat TUN aktif. Izin admin diminta sekali saat install; sesudahnya connect/stop TUN tanpa prompt.");
        ui.add_space(8.0);
        if self.mode == Mode::Tun {
            if crate::helper_client::default_socket_path().exists() {
                ui.strong("✓ Izin helper sudah diberikan (helper terpasang dan aktif).");
            } else if self.wizard_install_rx.is_some() {
                ui.label("Memasang helper… setujui prompt password admin bila muncul.");
            } else {
                if ui.button("Berikan izin & lanjut").clicked() {
                    self.wizard_install_helper();
                }
                if ui.button("Cek lagi").clicked() {
                    if crate::helper_client::default_socket_path().exists() {
                        self.notice = Some("Helper terdeteksi aktif.".into());
                    } else {
                        self.notice = Some("Helper belum terdeteksi. Selesaikan install dulu, atau beralih ke Proxy.".into());
                    }
                }
                ui.label("Tidak mau memberi izin? Beralih ke Proxy di atas dan lanjut tanpa izin apa pun.");
            }
        }
    }

    fn ui_wizard_terms(&mut self, ui: &mut egui::Ui) {
        ui.heading("Ketentuan");
        ui.label("Usque memakai layanan Cloudflare WARP. Sebelum membuat identitas WARP, baca dan setujui ketentuan Cloudflare:");
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.link("Ketentuan Layanan Cloudflare").clicked() {
                ui.ctx()
                    .open_url(egui::OpenUrl::new_tab("https://www.cloudflare.com/terms/"));
            }
            if ui.link("Kebijakan Privasi Cloudflare").clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(
                    "https://www.cloudflare.com/privacypolicy/",
                ));
            }
        });
        ui.add_space(8.0);
        let mut accepted = self.settings.terms_accepted;
        if ui
            .checkbox(
                &mut accepted,
                "Saya menyetujui Ketentuan Layanan Cloudflare dan kebijakan privasi WARP.",
            )
            .changed()
        {
            self.settings.terms_accepted = accepted;
            self.persist_active_settings();
        }
        ui.label("Langkah Identitas terkunci sampai persetujuan ini dicentang.");
    }

    fn ui_wizard_identity(&mut self, ui: &mut egui::Ui) {
        ui.heading("Identitas WARP");
        // Akun tersimpan valid: jalan pintas seperti George.
        if self.identity_ready() {
            ui.strong("✓ Akun WARP tersimpan ditemukan dan valid.");
            if ui.button("Lanjut dengan akun tersimpan").clicked() {
                self.identity_phase = IdentityPhase::Ready;
                self.wizard_goto(WizardStep::Settings);
            }
            ui.separator();
        }
        ui.horizontal(|ui| {
            ui.label("Nama akun:");
            ui.text_edit_singleline(&mut self.wizard_account_name);
        });
        ui.label("Pilih cara membuat identitas:");
        ui.radio_value(
            &mut self.identity_method,
            IdentityMethod::Free,
            "Register akun WARP gratis",
        );
        ui.radio_value(
            &mut self.identity_method,
            IdentityMethod::License,
            "Register + license key WARP+",
        );
        ui.radio_value(
            &mut self.identity_method,
            IdentityMethod::ZeroTrust,
            "Cloudflare Zero Trust (lanjutan)",
        );
        ui.add_space(6.0);
        match self.identity_method {
            IdentityMethod::Free => {
                ui.label("Membuat akun perangkat WARP gratis baru dan menyimpan config-nya di folder config Usque (hanya bisa dibaca user kamu).");
            }
            IdentityMethod::License => {
                ui.label("Register akun gratis lalu memasang license key WARP+ ke akun itu.");
                ui.horizontal(|ui| {
                    ui.label("License key:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.license_text)
                            .password(true)
                            .hint_text("xxxxxxxx-xxxxxxxx-xxxxxxxx"),
                    );
                });
            }
            IdentityMethod::ZeroTrust => {
                ui.label("Register perangkat ke tim Zero Trust dengan team token (JWT) dari admin tim kamu. Token hanya dipakai sekali, tidak disimpan.");
                if let Some(host) = zero_trust_guide_ui(
                    ui,
                    &mut self.wizard_team_domain,
                    &mut self.zt_open_fallback,
                ) {
                    self.zt_focus_jwt = true;
                    self.zt_token_pending = true;
                    self.begin_zt_session(&host, ZtContext::Wizard);
                }
                ui.horizontal(|ui| {
                    ui.label("Team token (JWT):");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.wizard_jwt_text)
                            .password(true)
                            .hint_text("eyJ…"),
                    );
                    if self.zt_focus_jwt {
                        resp.request_focus();
                        self.zt_focus_jwt = false;
                    }
                });
                if self.zt_token_pending {
                    ui.colored_label(
                        egui::Color32::from_rgb(200, 140, 40),
                        "Token berumur singkat — segera tempel dan tekan Register.",
                    );
                }
                if self.zt_from_callback {
                    ui.colored_label(
                        egui::Color32::from_rgb(60, 160, 80),
                        "Token diterima dari callback — klik Register.",
                    );
                }
            }
        }
        ui.add_space(8.0);
        match self.identity_phase {
            IdentityPhase::Idle => {
                let resp = ui.button("Register sekarang");
                if self.zt_focus_register {
                    resp.request_focus();
                    self.zt_focus_register = false;
                }
                if resp.clicked() {
                    self.wizard_start_identity();
                }
            }
            IdentityPhase::Submitting => {
                ui.label("Mendaftarkan akun WARP…");
            }
            IdentityPhase::Reconciling => {
                ui.label("Memeriksa hasil register…");
                if ui.button("Periksa hasil").clicked() {
                    self.wizard_reconcile_identity();
                }
            }
            IdentityPhase::Ready => {
                ui.strong("✓ Identitas siap. Tekan Lanjut.");
            }
            IdentityPhase::Interrupted => {
                ui.colored_label(
                    egui::Color32::from_rgb(200, 140, 40),
                    "Register terputus sebelum hasil pasti. Periksa hasil dulu: register mungkin sebenarnya sudah berhasil.",
                );
                ui.horizontal(|ui| {
                    if ui.button("Periksa hasil").clicked() {
                        self.wizard_reconcile_identity();
                    }
                    if ui.button("Register lagi").clicked() {
                        self.wizard_start_identity();
                    }
                });
                ui.label(
                    "Peringatan: register lagi tanpa memeriksa bisa membuat akun Cloudflare kedua.",
                );
            }
            IdentityPhase::Failed => {
                ui.colored_label(
                    egui::Color32::from_rgb(200, 60, 60),
                    "Register gagal terkonfirmasi (config tidak valid). Periksa jaringan lalu coba lagi.",
                );
                ui.horizontal(|ui| {
                    if ui.button("Periksa hasil").clicked() {
                        self.wizard_reconcile_identity();
                    }
                    if ui.button("Register lagi").clicked() {
                        self.wizard_start_identity();
                    }
                });
                ui.label("Peringatan: register lagi bisa membuat akun Cloudflare kedua bila register sebelumnya ternyata berhasil.");
            }
        }
    }

    fn ui_wizard_settings(&mut self, ui: &mut egui::Ui) {
        ui.heading("Pengaturan koneksi");
        ui.label("SNI bug: nama host yang dipakai sebagai SNI agar trafik lolos kuota aplikasi. Kosongkan bila internetmu tidak memakai trik SNI.");
        ui.horizontal(|ui| {
            ui.label("SNI bug:");
            ui.add(
                egui::TextEdit::singleline(&mut self.settings.sni_bug)
                    .hint_text("contoh: io.ruangguru.com (kosong = SNI default)"),
            );
        });
        ui.add_space(6.0);
        ui.label("Transport:");
        ui.radio_value(
            &mut self.settings.transport,
            Transport::Http2,
            "HTTP/2 (TCP 443) — bawaan, membawa UDP di dalam tunnel",
        );
        ui.radio_value(
            &mut self.settings.transport,
            Transport::Quic,
            "QUIC (HTTP/3, UDP)",
        );
        ui.radio_value(
            &mut self.settings.transport,
            Transport::Auto,
            "Otomatis (diagnosa memilih yang lolos)",
        );
        ui.add_space(6.0);
        ui.label("Tipe proxy lokal (mode Proxy):");
        ui.radio_value(
            &mut self.settings.proxy_type,
            ProxyType::Http,
            "HTTP (didukung hampir semua aplikasi)",
        );
        ui.radio_value(
            &mut self.settings.proxy_type,
            ProxyType::Socks5,
            "SOCKS5 (mendukung UDP)",
        );
        ui.horizontal(|ui| {
            ui.label("Port proxy:");
            ui.text_edit_singleline(&mut self.proxy_port_text);
        });
        self.sync_numeric_settings();
        if let Err(e) = self.settings.validate() {
            ui.colored_label(
                egui::Color32::from_rgb(200, 60, 60),
                format!("Pengaturan belum valid: {e}"),
            );
        }
    }

    fn ui_wizard_test(&mut self, ui: &mut egui::Ui) {
        ui.heading("Tes koneksi");
        ui.label("Tes menghubungkan sesuai mode terpilih lalu memeriksa trace Cloudflare. Hasil lolos berarti trafik benar-benar keluar lewat WARP.");
        ui.add_space(8.0);
        match &self.state {
            usque_logic::State::Connected { .. } => {
                if let Some(trace) = &self.trace {
                    ui.strong(format!(
                        "Terhubung. warp={:?}, egress {} ({})",
                        trace.warp,
                        trace.ip.as_deref().unwrap_or("?"),
                        trace.loc.as_deref().unwrap_or("?")
                    ));
                } else {
                    ui.label("Terhubung, menunggu verifikasi trace…");
                }
            }
            usque_logic::State::Connecting { .. } => {
                ui.label("Menghubungkan…");
            }
            usque_logic::State::Error { stage, detail } => {
                ui.colored_label(
                    egui::Color32::from_rgb(200, 60, 60),
                    format!("Tes gagal di tahap {}: {}", stage.label_id(), detail),
                );
                ui.label(
                    "Bila internetmu memakai kuota aplikasi, SNI bug harus diisi di langkah Pengaturan. \
                     Diagnosa otomatis mencoba kombinasi transport/port untuk SNI itu dan menerapkan yang lulus.",
                );
            }
            _ => {}
        }
        let test_failed = matches!(self.state, usque_logic::State::Error { .. });
        let diag_running = self.diag_rx.is_some();
        if test_failed || diag_running {
            ui.add_space(4.0);
            if ui
                .add_enabled(
                    !diag_running && self.registered(),
                    egui::Button::new("Diagnosa otomatis"),
                )
                .clicked()
            {
                self.start_diagnosis();
            }
            if diag_running {
                ui.label("Diagnosa berjalan…");
            }
            if test_failed || diag_running {
                for line in self
                    .log
                    .iter()
                    .rev()
                    .take(6)
                    .collect::<Vec<_>>()
                    .iter()
                    .rev()
                {
                    ui.monospace(line.render());
                }
            }
            if self.settings.winner.is_some() && self.settings.transport == Transport::Auto {
                ui.strong("Kombinasi lulus ditemukan dan diterapkan. Tekan Tes koneksi lagi.");
            }
        }
        ui.horizontal(|ui| {
            let busy = matches!(
                self.state,
                usque_logic::State::Connecting { .. } | usque_logic::State::Disconnecting
            );
            if ui
                .add_enabled(!busy, egui::Button::new("Tes koneksi"))
                .clicked()
            {
                self.wizard_test_passed = false;
                self.wizard_test_skipped = false;
                self.connect();
            }
            if matches!(self.state, usque_logic::State::Connected { .. })
                && ui.button("Putuskan").clicked()
            {
                self.disconnect();
            }
            if ui.button("Lewati tes").clicked() {
                self.wizard_test_skipped = true;
            }
        });
        if self.wizard_test_passed {
            ui.strong("✓ Tes lolos. Tekan Selesai untuk masuk ke aplikasi.");
        } else if self.wizard_test_skipped {
            ui.label(
                "Tes dilewati. Kamu bisa menekan Selesai, lalu mengetes kapan saja dari Beranda.",
            );
        }
    }

    /// Layar utama perlu menawarkan install helper bila mode TUN dipilih,
    /// tidak ada sesi aktif, dan socket helper belum ada.
    fn tun_needs_helper_install(mode: Mode, session_active: bool, socket_exists: bool) -> bool {
        mode == Mode::Tun && !session_active && !socket_exists
    }

    fn ui_home(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.heading(self.state.label_id());
            ui.add_space(8.0);
            let session_active = matches!(
                self.state,
                usque_logic::State::Connecting { .. }
                    | usque_logic::State::Connected { .. }
                    | usque_logic::State::Disconnecting
                    | usque_logic::State::CleanupFailed { .. }
            ) || self.core.is_some()
                || self.tun_session_active();
            ui.horizontal(|ui| {
                ui.add_enabled_ui(!session_active, |ui| {
                    ui.radio_value(&mut self.mode, Mode::Proxy, "Proxy");
                    ui.radio_value(&mut self.mode, Mode::Tun, "VPN (TUN)");
                });
            });
            ui.add_space(8.0);
            // Pemilih profil aktif (F25): ganti profil saat sesi
            // aktif meminta konfirmasi putus.
            if let Some(active) = self.store.active_profile().cloned() {
                let account_label = self
                    .store
                    .account(&active.account_id)
                    .map(|a| format!("{} ({})", a.name, a.kind.label_id()))
                    .unwrap_or_else(|| "?".to_string());
                ui.horizontal(|ui| {
                    ui.label("Profil:");
                    let mut chosen = active.id.clone();
                    egui::ComboBox::from_id_salt("profile_picker")
                        .selected_text(&active.name)
                        .show_ui(ui, |ui| {
                            for p in &self.store.profiles {
                                ui.selectable_value(&mut chosen, p.id.clone(), &p.name);
                            }
                        });
                    if chosen != active.id {
                        self.request_profile_switch(&chosen);
                    }
                });
                ui.label(format!("Akun: {account_label}"));
                if let Some(pending) = self.switch_pending.clone() {
                    let pending_name = self
                        .store
                        .profile(&pending)
                        .map(|p| p.name.clone())
                        .unwrap_or_default();
                    ui.label(format!(
                        "Ganti ke profil '{pending_name}' akan memutuskan sesi aktif dulu."
                    ));
                    ui.horizontal(|ui| {
                        if ui.button("Putuskan & ganti profil").clicked() {
                            self.switch_pending = None;
                            // Profil berganti hanya sesudah sesi
                            // benar-benar Disconnected (apply()).
                            self.pending_profile_switch = Some(pending.clone());
                            self.disconnect();
                            self.notice = Some(format!(
                                "Memutuskan sesi… profil '{pending_name}' aktif sesudah terputus."
                            ));
                        }
                        if ui.button("Batal").clicked() {
                            self.switch_pending = None;
                        }
                    });
                }
            }
            ui.add_space(12.0);
            // TUN tanpa helper (mis. user memilih Proxy di wizard lalu
            // beralih ke TUN): tawarkan install pkexec yang sama dengan
            // wizard, bukan jalan buntu ke skrip manual.
            if Self::tun_needs_helper_install(
                self.mode,
                session_active,
                crate::helper_client::default_socket_path().exists(),
            ) {
                if self.wizard_install_rx.is_some() {
                    ui.label("Memasang helper… setujui prompt password admin bila muncul.");
                } else {
                    ui.label(
                        "Mode TUN butuh helper root sekali install. Password admin \
                         diminta sekali; sesudahnya connect/stop TUN tanpa prompt.",
                    );
                    if ui.button("Pasang helper TUN").clicked() {
                        self.wizard_install_helper();
                    }
                }
                ui.add_space(12.0);
            } else if usque_logic::install_paths::needs_helper_reinstall(
                self.mode == Mode::Tun,
                session_active,
                crate::helper_client::default_socket_path().exists(),
                usque_logic::install_paths::installed_core_candidates()
                    .iter()
                    .any(|p| p.exists()),
                self.helper_stage.as_deref() == Some("validasi")
                    && self
                        .helper_message
                        .as_deref()
                        .is_some_and(|m| m.contains("core terpasang tidak ditemukan")),
            ) {
                // Helper terpasang tetapi core terpasang hilang
                // (dihapus manual): TUN tidak bisa jalan sampai
                // helper dipasang ulang; Proxy tetap memakai core
                // bawaan paket.
                ui.label(
                    "Core terpasang tidak ditemukan; pasang ulang helper agar TUN \
                     bisa jalan. Mode Proxy tetap bisa memakai core bawaan paket.",
                );
                if self.wizard_install_rx.is_some() {
                    ui.label("Memasang ulang helper… setujui prompt password admin bila muncul.");
                } else if ui.button("Pasang ulang helper").clicked() {
                    self.wizard_install_helper();
                }
                ui.add_space(12.0);
            }
            // Beda versi paket berjalan vs komponen terpasang
            // (F27 Bug 1): paket baru yang dijalankan langsung
            // tidak boleh diam-diam memakai helper/core lama.
            match self.installed_version_decision() {
                usque_logic::InstalledVersionDecision::PackageNewer { installed } => {
                    let installed_label = installed
                        .map(|v| format!("v{v}"))
                        .unwrap_or_else(|| "versi lama (tidak tercatat)".to_string());
                    egui::Frame::group(ui.style())
                        .fill(egui::Color32::from_rgb(120, 95, 20))
                        .show(ui, |ui| {
                            ui.label(format!(
                                "Komponen terpasang {installed_label}, paket ini v{}.                                  Helper/core terpasang belum ikut naik.",
                                env!("CARGO_PKG_VERSION")
                            ));
                            if self.wizard_install_rx.is_some() {
                                ui.label("Memperbarui komponen… setujui prompt password admin bila muncul.");
                            } else if session_active {
                                ui.label(
                                    "Putuskan koneksi dulu untuk memperbarui komponen:                                      helper tidak diperbarui di tengah sesi TUN aktif                                      (state sesi + journal), dan core berjalan tetap                                      versi lama sampai reconnect.",
                                );
                            } else if ui.button("Perbarui komponen terpasang").clicked() {
                                self.wizard_install_helper();
                            }
                        });
                    ui.add_space(8.0);
                }
                usque_logic::InstalledVersionDecision::InstalledNewer { installed } => {
                    ui.label(format!(
                        "Komponen terpasang v{installed} lebih baru dari paket ini v{};                          tidak diturunkan. Jalankan paket yang lebih baru untuk menyamakan.",
                        env!("CARGO_PKG_VERSION")
                    ));
                    ui.add_space(8.0);
                }
                _ => {}
            }
            // Update OTA tersedia / selesai (F27).
            if let Some(installed) = self.update_installed.clone() {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.label(&installed.summary);
                    if ui.button("Restart sekarang").clicked() {
                        self.restart_gui(ui.ctx());
                    }
                    ui.label(
                        "Restart hanya membuka ulang GUI; TUN yang aktif tetap jalan                          lewat daemon dan diadopsi GUI baru.",
                    );
                });
                ui.add_space(8.0);
            } else if let Some(release) = self.update_release.clone() {
                ui.horizontal(|ui| {
                    ui.label(format!("Update v{} tersedia.", release.version));
                    if ui.button("Lihat update").clicked() {
                        self.screen = Screen::Settings;
                    }
                });
                ui.add_space(8.0);
            }
            // Indikator watchdog auto-reconnect (F26) + jalan keluar
            // manual selama siklus reconnect/backoff berjalan.
            if let Some(status) = self.watchdog_status.clone() {
                ui.colored_label(egui::Color32::from_rgb(200, 140, 40), status);
                if self.watchdog_reconnecting && ui.button("Batalkan auto-reconnect").clicked() {
                    self.cancel_watchdog();
                    if self.session_active() {
                        self.disconnect();
                    }
                }
                ui.add_space(8.0);
            }
            match self.state {
                usque_logic::State::Connected { .. } | usque_logic::State::Connecting { .. } => {
                    if ui
                        .add(egui::Button::new("Putuskan").min_size(egui::vec2(180.0, 48.0)))
                        .clicked()
                    {
                        self.disconnect();
                    }
                }
                usque_logic::State::Disconnecting => {
                    ui.add_enabled(
                        false,
                        egui::Button::new("Memutuskan…").min_size(egui::vec2(180.0, 48.0)),
                    );
                    if self.force_stop_available {
                        ui.add_space(8.0);
                        ui.label(
                            "Helper belum mengonfirmasi berhenti. Paksa berhenti \
                             mengirim stop sekali lagi dan memeriksa status helper.",
                        );
                        let label = if self.force_stop_in_flight {
                            "Memaksa berhenti…"
                        } else {
                            "Paksa berhenti"
                        };
                        if ui
                            .add_enabled(
                                !self.force_stop_in_flight,
                                egui::Button::new(label).min_size(egui::vec2(180.0, 40.0)),
                            )
                            .clicked()
                        {
                            self.force_stop();
                        }
                    }
                }
                usque_logic::State::CleanupFailed { .. } => {
                    if ui
                        .add(
                            egui::Button::new("Coba cleanup lagi")
                                .min_size(egui::vec2(180.0, 48.0)),
                        )
                        .clicked()
                    {
                        self.disconnect();
                    }
                }
                _ => {
                    if ui
                        .add(egui::Button::new("Hubungkan").min_size(egui::vec2(180.0, 48.0)))
                        .clicked()
                    {
                        self.connect();
                    }
                }
            }
            if !self.registered() {
                ui.add_space(8.0);
                if ui.button("Register akun WARP").clicked() {
                    self.start_register();
                }
                ui.label("Menekan Register berarti menyetujui ToS Cloudflare WARP.");
            }
        });
        ui.separator();
        ui.label(format!(
            "Transport efektif: {}",
            self.settings.effective_transport().label_id()
        ));
        let sni = self.settings.effective_sni().to_string();
        ui.label(format!(
            "SNI: {}",
            if sni.is_empty() { "default" } else { &sni }
        ));
        if let Some(t) = &self.trace {
            ui.label(format!(
                "Egress WARP: {} ({}, colo {})",
                t.ip.as_deref().unwrap_or("?"),
                t.loc.as_deref().unwrap_or("?"),
                t.colo.as_deref().unwrap_or("?")
            ));
        }
        self.ui_traffic(ui);
        if self.active_mode() == Mode::Proxy {
            ui.label(format!(
                "Proxy lokal: {} 127.0.0.1:{}",
                self.settings.proxy_type.label_id(),
                self.settings.proxy_port
            ));
            self.ui_system_proxy_controls(ui);
        }
        if self.active_mode() == Mode::Tun {
            match (&self.helper_stage, &self.helper_message) {
                (Some(stage), Some(message)) if !message.trim().is_empty() => {
                    ui.label(format!("Helper TUN — stage {stage}: {message}"));
                }
                (Some(stage), _) => {
                    ui.label(format!("Helper TUN — stage {stage}"));
                }
                _ => {
                    ui.label(
                        "Mode TUN berjalan lewat helper (polkit): route + DNS per-link \
                         dengan cleanup terjamin.",
                    );
                }
            }
        }
    }

    /// Indikator trafik (F23) di Beranda saat terhubung.
    fn ui_traffic(&mut self, ui: &mut egui::Ui) {
        if !matches!(self.state, usque_logic::State::Connected { .. }) {
            return;
        }
        ui.separator();
        ui.strong("Trafik");
        match self.active_mode() {
            Mode::Tun => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!(
                        "Unduh {} · Unggah {}",
                        format_rate(self.traffic_rate.down_bps),
                        format_rate(self.traffic_rate.up_bps)
                    ));
                });
                if let (Some(start), Some(now)) = (self.traffic_start, self.traffic_prev) {
                    let (down, up) = session_total(&start, &now);
                    ui.label(format!(
                        "Total sesi: unduh {} · unggah {}",
                        format_bytes(down),
                        format_bytes(up)
                    ));
                }
                draw_sparkline(ui, &self.traffic_history);
                ui.label("Hijau: unduh · Biru: unggah (60 detik terakhir)");
            }
            Mode::Proxy => {
                ui.label(
                    "Trafik per-byte tidak tersedia di mode proxy (core tidak                      menyediakan counter). Indikasi aktivitas dari cek trace berkala:",
                );
                match (&self.trace, self.trace_latency_ms) {
                    (Some(t), Some(ms)) => {
                        ui.label(format!(
                            "Trace terakhir: warp aktif, egress {} ({}) · latensi {ms} ms",
                            t.ip.as_deref().unwrap_or("?"),
                            t.loc.as_deref().unwrap_or("?")
                        ));
                    }
                    (Some(t), None) => {
                        ui.label(format!(
                            "Trace terakhir: warp aktif, egress {} ({})",
                            t.ip.as_deref().unwrap_or("?"),
                            t.loc.as_deref().unwrap_or("?")
                        ));
                    }
                    _ => {
                        ui.label("Menunggu cek trace pertama…");
                    }
                }
            }
        }
    }

    /// Checkbox + status proxy sistem (F18), dipakai layar Proxy dan
    /// dicerminkan di Home. Toggle langsung menyimpan settings dan
    /// merekonsiliasi apply/restore.
    fn ui_system_proxy_controls(&mut self, ui: &mut egui::Ui) {
        let mut checked = self.settings.system_proxy;
        if ui.checkbox(&mut checked, "Proxy sistem").changed() {
            self.settings.system_proxy = checked;
            self.persist_active_settings();
            self.sync_system_proxy();
        }
        ui.label(
            "Bila aktif, aplikasi yang menghormati proxy sistem akan lewat WARP.              Aplikasi dengan setting proxy sendiri tidak terpengaruh.",
        );
        if self.system_proxy.is_applied() {
            ui.label(format!(
                "Proxy sistem aktif: {} 127.0.0.1:{} ({})",
                self.system_proxy
                    .applied_type()
                    .map(|t| t.label_id())
                    .unwrap_or("?"),
                self.system_proxy.applied_port().unwrap_or(0),
                backend_labels(&self.system_proxy.applied_backends())
            ));
        } else if self.settings.system_proxy {
            ui.label("Proxy sistem akan diterapkan begitu Proxy terhubung.");
        }
    }

    fn ui_proxy(&mut self, ui: &mut egui::Ui) {
        ui.heading("Proxy lokal");
        ui.label("Tipe proxy:");
        ui.horizontal(|ui| {
            let mut proxy_type = self.settings.proxy_type;
            let socks = ui
                .radio_value(&mut proxy_type, ProxyType::Socks5, "SOCKS5")
                .changed();
            let http = ui
                .radio_value(&mut proxy_type, ProxyType::Http, "HTTP")
                .changed();
            if socks || http {
                self.settings.proxy_type = proxy_type;
                self.persist_active_settings();
                // Ganti tipe saat terhubung = restart core + re-apply
                // proxy sistem dengan field tipe baru.
                self.restart_proxy_core();
            }
        });
        ui.label("SOCKS5 mendukung UDP; HTTP (CONNECT) hanya TCP.");
        ui.label(format!(
            "{}: {}:{}",
            self.settings.proxy_type.label_id(),
            self.settings.bind,
            self.settings.proxy_port
        ));
        ui.label("Bind default 127.0.0.1 — proxy tidak terbuka ke jaringan lokal.");
        ui.horizontal(|ui| {
            ui.label("Alamat bind:");
            ui.text_edit_singleline(&mut self.settings.bind);
        });
        ui.horizontal(|ui| {
            ui.label("Port:");
            ui.text_edit_singleline(&mut self.proxy_port_text);
        });
        if ui.button("Simpan").clicked() {
            self.sync_numeric_settings();
            match self.settings.validate() {
                Ok(()) => {
                    self.persist_active_settings();
                    self.notice = Some("Pengaturan proxy tersimpan.".into());
                    // Port berubah saat Connected+tercek = re-apply.
                    self.sync_system_proxy();
                }
                Err(e) => self.notice = Some(e),
            }
        }
        ui.separator();
        self.ui_system_proxy_controls(ui);
    }

    /// Layar Akun & Profil (F25): kelola banyak akun WARP dan
    /// profil jaringan (SNI bug per profil), seperti George.
    fn ui_accounts(&mut self, ui: &mut egui::Ui) {
        ui.heading("Akun & Profil");
        ui.label(
            "Profil memilih akun + pengaturan jaringan (SNI bug, transport, endpoint). \
             Buat profil berbeda untuk bug host yang berbeda.",
        );
        ui.separator();
        ui.strong("Akun WARP");
        if self.store.accounts.is_empty() {
            ui.label("Belum ada akun. Tambahkan akun di bawah atau lewat wizard.");
        }
        let accounts = self.store.accounts.clone();
        for acc in &accounts {
            let valid = self.account_config_valid(acc);
            let users = self.store.profiles_using(&acc.id);
            ui.horizontal_wrapped(|ui| {
                ui.strong(&acc.name);
                ui.label(acc.kind.label_id());
                ui.label(if valid {
                    "✓ config valid"
                } else if acc.needs_enrollment() && self.account_config_file_valid(acc) {
                    "✗ belum enroll device key"
                } else {
                    "✗ config belum valid"
                });
                if !users.is_empty() {
                    ui.label(format!("dipakai: {}", users.join(", ")));
                }
            });
            ui.horizontal(|ui| {
                if self.rename_account.as_ref().map(|(id, _)| id.as_str()) == Some(acc.id.as_str())
                {
                    let mut text = self.rename_account.as_ref().unwrap().1.clone();
                    ui.text_edit_singleline(&mut text);
                    if let Some((_, t)) = &mut self.rename_account {
                        *t = text;
                    }
                    if ui.button("Simpan nama").clicked() {
                        let name = self.rename_account.take().unwrap().1;
                        match self.store.rename_account(&acc.id, &name) {
                            Ok(()) => {
                                self.persist_store();
                                self.sync_tray_profiles();
                            }
                            Err(e) => self.notice = Some(e),
                        }
                    }
                    if ui.button("Batal").clicked() {
                        self.rename_account = None;
                    }
                } else {
                    if ui.button("Ganti nama").clicked() {
                        self.rename_account = Some((acc.id.clone(), acc.name.clone()));
                    }
                    if acc.needs_enrollment()
                        && self.account_config_file_valid(acc)
                        && self.account_busy.is_none()
                        && ui.button("Perbarui enrollment").clicked()
                    {
                        self.start_enroll(&acc.id);
                    }
                    if !valid
                        && !acc.needs_enrollment()
                        && self.account_busy.is_none()
                        && ui.button("Register ulang").clicked()
                    {
                        let method = match acc.kind {
                            AccountKind::Warp => IdentityMethod::Free,
                            AccountKind::WarpPlus => IdentityMethod::License,
                            AccountKind::ZeroTrust => IdentityMethod::ZeroTrust,
                        };
                        self.new_account_method = method;
                        self.notice = Some(format!(
                            "Isi data {} di form Tambah akun lalu tekan Register untuk akun ini.",
                            acc.kind.label_id()
                        ));
                        self.new_account_name = acc.name.clone();
                    }
                    if self.delete_account_confirm.as_deref() == Some(acc.id.as_str()) {
                        ui.label("Hapus akun ini beserta config-nya?");
                        if ui.button("Ya, hapus").clicked() {
                            self.delete_account_confirm = None;
                            self.delete_account(&acc.id);
                        }
                        if ui.button("Batal").clicked() {
                            self.delete_account_confirm = None;
                        }
                    } else if ui.button("Hapus").clicked() {
                        if !users.is_empty() {
                            self.notice = Some(format!(
                                "Akun masih dipakai profil: {}. Hapus atau alihkan profil itu dulu.",
                                users.join(", ")
                            ));
                        } else {
                            self.delete_account_confirm = Some(acc.id.clone());
                        }
                    }
                }
            });
            ui.add_space(4.0);
        }
        ui.separator();
        ui.strong("Tambah akun");
        ui.horizontal(|ui| {
            ui.label("Nama akun:");
            ui.text_edit_singleline(&mut self.new_account_name);
        });
        ui.radio_value(
            &mut self.new_account_method,
            IdentityMethod::Free,
            "Register akun WARP gratis",
        );
        ui.radio_value(
            &mut self.new_account_method,
            IdentityMethod::License,
            "Register + license key WARP+",
        );
        ui.radio_value(
            &mut self.new_account_method,
            IdentityMethod::ZeroTrust,
            "Cloudflare Zero Trust (team token JWT)",
        );
        match self.new_account_method {
            IdentityMethod::Free => {
                ui.label("Membuat akun perangkat WARP gratis baru.");
            }
            IdentityMethod::License => {
                ui.horizontal(|ui| {
                    ui.label("License key:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_account_license)
                            .password(true)
                            .hint_text("xxxxxxxx-xxxxxxxx-xxxxxxxx"),
                    );
                });
            }
            IdentityMethod::ZeroTrust => {
                if let Some(host) = zero_trust_guide_ui(
                    ui,
                    &mut self.new_account_team_domain,
                    &mut self.zt_open_fallback,
                ) {
                    self.zt_focus_jwt = true;
                    self.zt_token_pending = true;
                    self.begin_zt_session(&host, ZtContext::Accounts);
                }
                ui.horizontal(|ui| {
                    ui.label("Team token (JWT):");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.new_account_jwt)
                            .password(true)
                            .hint_text("eyJ…"),
                    );
                    if self.zt_focus_jwt {
                        resp.request_focus();
                        self.zt_focus_jwt = false;
                    }
                });
                if self.zt_token_pending {
                    ui.colored_label(
                        egui::Color32::from_rgb(200, 140, 40),
                        "Token berumur singkat — segera tempel dan tekan Register.",
                    );
                }
                if self.zt_from_callback {
                    ui.colored_label(
                        egui::Color32::from_rgb(60, 160, 80),
                        "Token diterima dari callback — klik Register.",
                    );
                }
            }
        }
        let busy = self.account_busy.is_some();
        if busy {
            ui.label("Register berjalan…");
        } else {
            let resp = ui.button("Tambah & register akun");
            if self.zt_focus_register {
                resp.request_focus();
                self.zt_focus_register = false;
            }
            if resp.clicked() {
                self.submit_new_account();
            }
        }
        ui.add_space(6.0);
        ui.label("Atau impor config.json WARP yang sudah ada:");
        ui.horizontal(|ui| {
            ui.label("Path config:");
            ui.text_edit_singleline(&mut self.new_account_import);
        });
        if ui.button("Impor config sebagai akun").clicked() {
            self.import_account_config();
        }
        ui.separator();
        ui.strong("Profil jaringan");
        let profiles = self.store.profiles.clone();
        let active_id = self.store.active_profile().map(|p| p.id.clone());
        for p in &profiles {
            let is_active = active_id.as_deref() == Some(p.id.as_str());
            let acc_name = self
                .store
                .account(&p.account_id)
                .map(|a| a.name.clone())
                .unwrap_or_else(|| "?".to_string());
            ui.horizontal_wrapped(|ui| {
                if is_active {
                    ui.strong(format!("● {}", p.name));
                } else {
                    ui.label(format!("○ {}", p.name));
                }
                ui.label(format!("akun: {acc_name}"));
                ui.label(format!(
                    "SNI: {}",
                    if p.settings.effective_sni().is_empty() {
                        "default".to_string()
                    } else {
                        p.settings.effective_sni().to_string()
                    }
                ));
            });
            ui.horizontal(|ui| {
                if !is_active && ui.button("Jadikan aktif").clicked() {
                    self.request_profile_switch(&p.id);
                }
                if ui.button("Duplikat").clicked() {
                    let base = format!("{} salinan", p.name);
                    match self.store.duplicate_profile(&p.id, &base) {
                        Ok(_) => {
                            self.persist_store();
                            self.sync_tray_profiles();
                        }
                        Err(e) => self.notice = Some(e),
                    }
                }
                if self.rename_profile.as_ref().map(|(id, _)| id.as_str()) == Some(p.id.as_str()) {
                    let mut text = self.rename_profile.as_ref().unwrap().1.clone();
                    ui.text_edit_singleline(&mut text);
                    if let Some((_, t)) = &mut self.rename_profile {
                        *t = text;
                    }
                    if ui.button("Simpan nama").clicked() {
                        let name = self.rename_profile.take().unwrap().1;
                        match self.store.rename_profile(&p.id, &name) {
                            Ok(()) => {
                                self.persist_store();
                                self.sync_tray_profiles();
                            }
                            Err(e) => self.notice = Some(e),
                        }
                    }
                    if ui.button("Batal").clicked() {
                        self.rename_profile = None;
                    }
                } else if ui.button("Ganti nama").clicked() {
                    self.rename_profile = Some((p.id.clone(), p.name.clone()));
                }
                if self.delete_profile_confirm.as_deref() == Some(p.id.as_str()) {
                    ui.label("Hapus profil ini?");
                    if ui.button("Ya, hapus").clicked() {
                        self.delete_profile_confirm = None;
                        match self.store.delete_profile(&p.id) {
                            Ok(_) => {
                                // Settings kerja mengikuti profil aktif baru.
                                if let Some(ap) = self.store.active_profile().cloned() {
                                    self.settings = ap.settings.clone();
                                    self.sync_numeric_texts();
                                }
                                self.persist_store();
                                self.sync_tray_profiles();
                            }
                            Err(e) => self.notice = Some(e),
                        }
                    }
                    if ui.button("Batal").clicked() {
                        self.delete_profile_confirm = None;
                    }
                } else if ui.button("Hapus").clicked() {
                    self.delete_profile_confirm = Some(p.id.clone());
                }
            });
            ui.add_space(4.0);
        }
        ui.separator();
        ui.strong("Tambah profil");
        ui.horizontal(|ui| {
            ui.label("Nama profil:");
            ui.text_edit_singleline(&mut self.new_profile_name);
        });
        ui.horizontal(|ui| {
            ui.label("Akun:");
            let selected = self
                .new_profile_account
                .clone()
                .or_else(|| self.store.active_account().map(|a| a.id.clone()));
            let selected_name = selected
                .as_deref()
                .and_then(|id| self.store.account(id))
                .map(|a| a.name.clone())
                .unwrap_or_else(|| "—".to_string());
            let mut chosen = selected.clone().unwrap_or_default();
            egui::ComboBox::from_id_salt("new_profile_account")
                .selected_text(selected_name)
                .show_ui(ui, |ui| {
                    for a in &self.store.accounts {
                        ui.selectable_value(&mut chosen, a.id.clone(), &a.name);
                    }
                });
            if !chosen.is_empty() {
                self.new_profile_account = Some(chosen);
            }
        });
        ui.label("Pengaturan awal disalin dari profil aktif; ubah sesudahnya di Pengaturan.");
        if ui.button("Tambah profil").clicked() {
            let account_id = self
                .new_profile_account
                .clone()
                .or_else(|| self.store.active_account().map(|a| a.id.clone()));
            match account_id {
                Some(acc) => {
                    self.sync_numeric_settings();
                    match self.store.add_profile(
                        &self.new_profile_name.clone(),
                        &acc,
                        self.settings.clone(),
                    ) {
                        Ok(p) => {
                            self.new_profile_name.clear();
                            self.notice = Some(format!("Profil '{}' dibuat.", p.name));
                            self.persist_store();
                            self.sync_tray_profiles();
                        }
                        Err(e) => self.notice = Some(e),
                    }
                }
                None => {
                    self.notice = Some("Belum ada akun. Tambah akun dulu.".into());
                }
            }
        }
    }

    fn sync_numeric_texts(&mut self) {
        self.proxy_port_text = self.settings.proxy_port.to_string();
        self.connect_port_text = self.settings.connect_port.to_string();
        self.mtu_text = self.settings.mtu.to_string();
    }

    /// Form Tambah akun: buat akun (atau pakai akun belum valid
    /// dengan nama sama untuk register ulang), lalu register.
    fn submit_new_account(&mut self) {
        let secret = match self.new_account_method {
            IdentityMethod::Free => None,
            IdentityMethod::License => match validate_license_key(&self.new_account_license) {
                Ok(()) => Some(self.new_account_license.trim().to_string()),
                Err(e) => {
                    self.notice = Some(e);
                    return;
                }
            },
            IdentityMethod::ZeroTrust => match validate_jwt(&self.new_account_jwt) {
                Ok(()) => {
                    let jwt = self.new_account_jwt.trim().to_string();
                    self.new_account_jwt.clear();
                    Some(jwt)
                }
                Err(e) => {
                    self.notice = Some(e);
                    return;
                }
            },
        };
        let kind = match self.new_account_method {
            IdentityMethod::Free => AccountKind::Warp,
            IdentityMethod::License => AccountKind::WarpPlus,
            IdentityMethod::ZeroTrust => AccountKind::ZeroTrust,
        };
        // Register ulang: nama sama dengan akun yang config-nya
        // belum valid → pakai akun itu, jangan buat duplikat.
        let existing = self
            .store
            .accounts
            .iter()
            .find(|a| {
                a.name
                    .trim()
                    .eq_ignore_ascii_case(self.new_account_name.trim())
                    && !self.account_config_valid(a)
            })
            .map(|a| a.id.clone());
        let account_id = match existing {
            Some(id) => id,
            None => match self
                .store
                .add_account(&self.new_account_name.clone(), kind, now_unix())
            {
                Ok(acc) => acc.id,
                Err(e) => {
                    self.notice = Some(e);
                    return;
                }
            },
        };
        self.persist_store();
        self.start_account_register(&account_id, self.new_account_method, secret);
    }

    /// Impor config.json existing: validasi bentuk, salin ke folder
    /// akun baru (0600), buat profil untuknya bila belum ada profil.
    fn import_account_config(&mut self) {
        let src = std::path::PathBuf::from(self.new_account_import.trim());
        let text = match std::fs::read_to_string(&src) {
            Ok(t) => t,
            Err(e) => {
                self.notice = Some(format!("Config tidak bisa dibaca: {e}"));
                return;
            }
        };
        if !config_looks_valid(&text) {
            self.notice = Some(
                "File itu bukan config WARP yang valid (id/access_token/private_key tidak lengkap)."
                    .into(),
            );
            return;
        }
        let name = if self.new_account_name.trim().is_empty() {
            "Akun impor".to_string()
        } else {
            self.new_account_name.trim().to_string()
        };
        let acc = match self.store.add_account(&name, AccountKind::Warp, now_unix()) {
            Ok(a) => a,
            Err(e) => {
                self.notice = Some(e);
                return;
            }
        };
        let dest = paths::account_config_path(&acc);
        if let Some(parent) = dest.parent() {
            let _ = std::fs::create_dir_all(parent);
            set_dir_permissions(parent);
        }
        match std::fs::write(&dest, &text) {
            Ok(()) => {
                set_config_permissions(&dest);
                if self.store.profiles.is_empty() {
                    let _ = self
                        .store
                        .add_profile("Profil utama", &acc.id, self.settings.clone());
                }
                self.persist_store();
                self.sync_tray_profiles();
                self.notice = Some(format!("Akun '{}' terimpor dan valid.", acc.name));
            }
            Err(e) => {
                let _ = self.store.delete_account(&acc.id);
                self.notice = Some(format!("Gagal menyalin config: {e}"));
            }
        }
    }

    /// Hapus akun + file config-nya (blokir profil dicek store).
    fn delete_account(&mut self, id: &str) {
        match self.store.delete_account(id) {
            Ok(acc) => {
                let cfg = paths::account_config_path(&acc);
                let _ = std::fs::remove_file(&cfg);
                if let Some(parent) = cfg.parent() {
                    // Folder akun accounts/<id> ikut dibersihkan;
                    // config.json root (akun utama migrasi) tidak
                    // menghapus folder config dir.
                    if parent != paths::config_dir() {
                        let _ = std::fs::remove_dir_all(parent);
                    }
                }
                self.persist_store();
                self.notice = Some(format!("Akun '{}' dihapus.", acc.name));
            }
            Err(e) => self.notice = Some(e),
        }
    }

    fn ui_settings(&mut self, ui: &mut egui::Ui) {
        ui.heading("Pengaturan lanjutan");
        // Editor per profil (F25): draft terpisah dari settings
        // kerja profil aktif agar connect tidak ikut berubah
        // sebelum disimpan.
        if self
            .edit_profile_id
            .as_deref()
            .map(|id| self.store.profile(id).is_none())
            .unwrap_or(true)
        {
            self.edit_profile_id = self.store.active_profile().map(|p| p.id.clone());
            if let Some(p) = self.store.active_profile().cloned() {
                self.edit_settings = p.settings;
                self.sync_edit_texts();
            }
        }
        let edit_id = self.edit_profile_id.clone().unwrap_or_default();
        let edit_name = self
            .store
            .profile(&edit_id)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "—".to_string());
        let is_active =
            self.store.active_profile().map(|p| p.id.as_str()) == Some(edit_id.as_str());
        ui.horizontal(|ui| {
            ui.label("Profil yang diedit:");
            let mut chosen = edit_id.clone();
            egui::ComboBox::from_id_salt("edit_profile_picker")
                .selected_text(&edit_name)
                .show_ui(ui, |ui| {
                    for p in &self.store.profiles {
                        ui.selectable_value(&mut chosen, p.id.clone(), &p.name);
                    }
                });
            if chosen != edit_id {
                self.edit_profile_id = Some(chosen.clone());
                if let Some(p) = self.store.profile(&chosen).cloned() {
                    self.edit_settings = p.settings;
                    self.sync_edit_texts();
                }
            }
            if is_active {
                ui.label("(profil aktif)");
            }
        });
        ui.label("Transport:");
        ui.radio_value(
            &mut self.edit_settings.transport,
            Transport::Auto,
            "Otomatis (diagnosa)",
        );
        ui.radio_value(
            &mut self.edit_settings.transport,
            Transport::Quic,
            "QUIC (HTTP/3)",
        );
        ui.radio_value(
            &mut self.edit_settings.transport,
            Transport::Http2,
            "HTTP/2 (TCP)",
        );
        ui.horizontal(|ui| {
            ui.label("SNI bug (kosong = default):");
            ui.text_edit_singleline(&mut self.edit_settings.sni_bug);
        });
        ui.horizontal(|ui| {
            ui.label("Endpoint IPv4:");
            ui.text_edit_singleline(&mut self.edit_settings.endpoint_v4);
        });
        ui.horizontal(|ui| {
            ui.label("Port koneksi:");
            ui.text_edit_singleline(&mut self.edit_connect_port_text);
        });
        ui.horizontal(|ui| {
            ui.label("MTU:");
            ui.text_edit_singleline(&mut self.edit_mtu_text);
        });
        ui.horizontal(|ui| {
            ui.label("DNS IPv4:");
            ui.text_edit_singleline(&mut self.edit_settings.dns_v4);
        });
        ui.horizontal(|ui| {
            ui.label("DNS IPv6:");
            ui.text_edit_singleline(&mut self.edit_settings.dns_v6);
        });
        ui.horizontal(|ui| {
            ui.label("Port proxy:");
            ui.text_edit_singleline(&mut self.edit_proxy_port_text);
        });
        if let Some(w) = &self.edit_settings.winner {
            ui.label(format!(
                "Winner diagnosa profil ini: {:?} port {} endpoint {} SNI {}",
                w.transport,
                w.connect_port,
                w.endpoint,
                if w.sni.is_empty() { "default" } else { &w.sni }
            ));
        }
        if ui.button("Simpan pengaturan").clicked() {
            self.sync_edit_numeric();
            match self.edit_settings.validate() {
                Ok(()) => {
                    let draft = self.edit_settings.clone();
                    match self.store.update_profile_settings(&edit_id, draft.clone()) {
                        Ok(()) => {
                            if is_active {
                                self.settings = draft;
                                self.sync_numeric_texts();
                                self.persist_active_settings();
                            } else {
                                self.persist_store();
                            }
                            self.notice =
                                Some(format!("Pengaturan profil '{edit_name}' tersimpan."));
                            self.sync_system_proxy();
                        }
                        Err(e) => self.notice = Some(e),
                    }
                }
                Err(e) => self.notice = Some(e),
            }
        }
        ui.separator();
        ui.heading("Auto-reconnect");
        ui.label(
            "Watchdog memeriksa kesehatan koneksi saat terhubung dan \
             menyambung ulang profil yang sama bila koneksi benar-benar \
             macet (terhubung tetapi trafik tidak mengalir), maksimum 5 \
             percobaan dengan backoff. Pengaturan global, berlaku semua \
             profil.",
        );
        let mut auto_reconnect = self.store.auto_reconnect;
        if ui
            .checkbox(&mut auto_reconnect, "Auto-reconnect saat koneksi macet")
            .changed()
        {
            self.store.auto_reconnect = auto_reconnect;
            self.persist_store();
            if auto_reconnect {
                self.push_log("auto-reconnect diaktifkan".into());
                self.start_watchdog();
            } else {
                self.push_log("auto-reconnect dimatikan".into());
                self.cancel_watchdog();
            }
        }
        ui.label("Sensitivitas:");
        let mut sensitivity = self.store.auto_reconnect_sensitivity;
        let santai = ui
            .radio_value(
                &mut sensitivity,
                Sensitivity::Relaxed,
                "Santai (disarankan): trafik yang mengalir tidak pernah diputus; \
                 reconnect hanya saat macet nyata, jeda minimal 5 menit \
                 antar auto-reconnect",
            )
            .changed();
        let cepat = ui
            .radio_value(
                &mut sensitivity,
                Sensitivity::Fast,
                "Cepat: deteksi sekitar 8-13 detik seperti versi lama; \
                 bisa reconnect saat jaringan sekadar lambat/jitter",
            )
            .changed();
        if santai || cepat {
            self.store.auto_reconnect_sensitivity = sensitivity;
            self.persist_store();
            self.push_log(format!(
                "sensitivitas auto-reconnect: {}",
                sensitivity.label_id()
            ));
            self.watchdog.set_sensitivity(sensitivity);
            // Thread probe memakai angka sensitivitas saat start:
            // mulai ulang agar angka baru berlaku seketika.
            if self.watchdog_rx.is_some() && !self.watchdog_reconnecting {
                self.stop_watchdog_thread();
                self.start_watchdog();
            }
        }
        ui.separator();
        self.ui_update(ui);
        ui.separator();
        ui.heading("Wizard");
        ui.label(
            "Wizard panduan awal (register, izin TUN, pengaturan, tes) \
             bisa dijalankan lagi kapan pun. Akun, profil, dan \
             pengaturan yang ada tetap dipertahankan; langkah \
             Identitas menawarkan akun tersimpan.",
        );
        if ui.button("Jalankan wizard lagi").clicked() {
            self.rerun_wizard();
        }
        ui.separator();
        self.ui_uninstall(ui);
    }

    /// Pengaturan > Update (F27 OTA): periksa, info versi/catatan,
    /// install dengan progress, restart. Dua pilihan eksplisit
    /// bila TUN aktif (keamanan komponen di tengah sesi).
    fn ui_update(&mut self, ui: &mut egui::Ui) {
        ui.heading("Update");
        let (form, _, _) = crate::ota::detect_form();
        let installed_label = self
            .installed_version
            .or(self.helper_version)
            .map(|v| format!("v{v}"))
            .unwrap_or_else(|| {
                if Self::helper_installed() {
                    "versi lama (tidak tercatat)".to_string()
                } else {
                    "belum terpasang".to_string()
                }
            });
        ui.label(format!(
            "Versi berjalan: v{} ({}) · Komponen terpasang: {installed_label}",
            env!("CARGO_PKG_VERSION"),
            form.label_id()
        ));
        ui.label(
            "Update diunduh dari rilis GitHub BlueHat358/usque-gui dan diverifikasi              SHA256 sebelum dipasang. Tidak ada update diam-diam: unduh/install              hanya sesudah kamu menekan Install update.",
        );
        let mut auto_check = self.store.check_updates_on_start;
        if ui
            .checkbox(&mut auto_check, "Periksa update otomatis saat GUI dibuka")
            .changed()
        {
            self.store.check_updates_on_start = auto_check;
            self.persist_store();
            self.push_log(format!(
                "periksa update otomatis {}",
                if auto_check {
                    "diaktifkan"
                } else {
                    "dimatikan"
                }
            ));
        }
        let busy = self.update_rx.is_some() || self.update_installing;
        if ui
            .add_enabled(!busy, egui::Button::new("Periksa update"))
            .clicked()
        {
            self.start_update_check(true);
        }
        if let Some(status) = self.update_status.clone() {
            ui.label(status);
        }
        if let Some((downloaded, total)) = self.update_progress {
            let frac = if total > 0 {
                downloaded as f32 / total as f32
            } else {
                0.0
            };
            ui.add(egui::ProgressBar::new(frac).show_percentage().text(format!(
                "{} / {}",
                usque_logic::format_bytes(downloaded),
                usque_logic::format_bytes(total)
            )));
        }
        if let Some(installed) = self.update_installed.clone() {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.label(&installed.summary);
                if ui.button("Restart sekarang").clicked() {
                    self.restart_gui(ui.ctx());
                }
                ui.label(
                    "Restart hanya membuka ulang GUI ke versi baru. TUN yang aktif                      tidak diputus: daemon helper tetap jalan dan GUI baru mengadopsi                      sesi. Proxy yang aktif berhenti dan dihubungkan lagi manual.",
                );
            });
            return;
        }
        let Some(release) = self.update_release.clone() else {
            return;
        };
        ui.separator();
        ui.strong(format!(
            "Update tersedia: v{} (berjalan v{})",
            release.version,
            env!("CARGO_PKG_VERSION")
        ));
        if !release.notes.trim().is_empty() {
            egui::ScrollArea::vertical()
                .id_salt("update-notes")
                .max_height(160.0)
                .show(ui, |ui| {
                    ui.label(release.notes.trim());
                });
        }
        if self.update_installing || self.update_pending_prepared.is_some() {
            ui.label("Update berjalan… lihat progress di atas dan log Diagnostik.");
            return;
        }
        let helper_installed = Self::helper_installed();
        // Fase konfirmasi: unduhan sudah terverifikasi, TUN boleh
        // masih jalan sampai user memilih.
        if let Some(prepared) = self.update_prepared.clone() {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.strong(format!(
                    "Unduhan update v{} terverifikasi (SHA256 cocok).",
                    prepared.release.version
                ));
                if self.tun_active() && helper_installed {
                    ui.label(
                        "Install lengkap akan memutus TUN sebentar: putuskan dengan \
                         cleanup terverifikasi, update komponen + GUI, lalu sambung \
                         kembali profil yang sama otomatis. Komponen tidak \
                         diperbarui di tengah sesi TUN aktif karena helper memegang \
                         state sesi dan journal, dan core berjalan tetap versi lama \
                         sampai reconnect.",
                    );
                    if ui.button("Putuskan, install, sambung lagi").clicked() {
                        self.confirm_update_full(prepared.clone());
                    }
                    ui.label("Pilihan utama: semua komponen ikut naik sekarang.");
                    if ui.button("Update GUI saja, komponen nanti").clicked() {
                        self.start_install_prepared(prepared.clone(), false);
                    }
                    ui.label(
                        "TUN tetap jalan; restart GUI mengadopsi sesi. Pemberitahuan \
                         komponen tertinggal tetap tampil sampai komponen \
                         diperbarui saat TUN putus.",
                    );
                } else {
                    if ui.button("Install update sekarang").clicked() {
                        self.start_install_prepared(prepared.clone(), helper_installed);
                    }
                    if helper_installed {
                        ui.label(
                            "GUI dan komponen terpasang diperbarui sekaligus \
                             (password admin sekali untuk komponen).",
                        );
                    }
                }
                if ui.button("Batalkan update").clicked() {
                    self.update_prepared = None;
                    self.update_release = None;
                    self.update_status =
                        Some("Update dibatalkan; unduhan terverifikasi tetap di cache.".into());
                    self.push_log("update dibatalkan user sesudah unduh".into());
                }
            });
            return;
        }
        if self.update_preparing {
            ui.label("Mengunduh dan memverifikasi update… TUN tetap jalan selama unduhan.");
            return;
        }
        if self.tun_active() && helper_installed {
            ui.label(
                "TUN sedang aktif. Unduhan + verifikasi SHA256 aman dilakukan selagi \
                 terhubung; sesudahnya kamu diminta konfirmasi sebelum TUN diputus \
                 sebentar untuk install komponen.",
            );
            if ui.button("Unduh update (TUN tetap jalan)").clicked() {
                self.start_update_prepare(release.clone(), None);
            }
        } else if ui.button("Install update").clicked() {
            self.start_update_prepare(release.clone(), Some(helper_installed));
        }
        if ui.button("Tetap di versi ini").clicked() {
            self.store.dismissed_update_version = Some(release.version.to_string());
            self.persist_store();
            self.update_release = None;
            self.update_status = Some(format!(
                "Tetap di v{}. Update v{} tidak ditampilkan lagi oleh pemeriksaan \
                 otomatis; Periksa update manual tetap menampilkannya.",
                env!("CARGO_PKG_VERSION"),
                release.version
            ));
            self.push_log(format!(
                "update v{} dilewati atas pilihan user (tetap di versi ini)",
                release.version
            ));
        }
    }

    fn sync_edit_texts(&mut self) {
        self.edit_proxy_port_text = self.edit_settings.proxy_port.to_string();
        self.edit_connect_port_text = self.edit_settings.connect_port.to_string();
        self.edit_mtu_text = self.edit_settings.mtu.to_string();
    }

    fn sync_edit_numeric(&mut self) {
        if let Ok(v) = self.edit_proxy_port_text.trim().parse::<u16>() {
            self.edit_settings.proxy_port = v;
        }
        if let Ok(v) = self.edit_connect_port_text.trim().parse::<u16>() {
            self.edit_settings.connect_port = v;
        }
        if let Ok(v) = self.edit_mtu_text.trim().parse::<u16>() {
            self.edit_settings.mtu = v;
        }
    }

    /// Uninstall bersih dari GUI (F22): konfirmasi dua langkah,
    /// pilihan hapus config terpisah (bawaan tidak).
    fn ui_uninstall(&mut self, ui: &mut egui::Ui) {
        ui.heading("Uninstall");
        if let Some(done) = self.uninstall_done.clone() {
            ui.label(done);
            ui.horizontal_wrapped(|ui| {
                if ui.button("Jalankan wizard lagi").clicked() {
                    self.rerun_wizard();
                }
                if ui.button("Keluar").clicked() {
                    self.allow_close = true;
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            return;
        }
        if self.uninstall_rx.is_some() || self.uninstall_pending {
            ui.label("Uninstall berjalan… setujui prompt password admin bila muncul.");
            return;
        }
        if !self.uninstall_confirm {
            ui.label(
                "Mencopot helper TUN dan semua yang terpasang persisten di sistem, \
                 bukan hanya menghapus folder paket.",
            );
            if ui.button("Uninstall Usque").clicked() {
                self.uninstall_confirm = true;
            }
            return;
        }
        ui.label(uninstall_confirmation_text(self.uninstall_delete_config));
        let existing = Self::existing_uninstall_paths();
        if existing.is_empty() {
            ui.label("Tidak ada artefak terpasang yang terdeteksi saat ini.");
        } else {
            ui.label(format!(
                "File yang akan dicabut ({} terdeteksi):",
                existing.len()
            ));
            egui::ScrollArea::vertical()
                .max_height(140.0)
                .show(ui, |ui| {
                    for p in &existing {
                        ui.monospace(p.display().to_string());
                    }
                });
        }
        ui.checkbox(
            &mut self.uninstall_delete_config,
            "Hapus juga config & akun WARP tersimpan",
        );
        ui.horizontal_wrapped(|ui| {
            if ui.button("Ya, uninstall").clicked() {
                self.start_uninstall();
            }
            if ui.button("Batal").clicked() {
                self.uninstall_confirm = false;
            }
        });
    }

    fn ui_diagnostics(&mut self, ui: &mut egui::Ui) {
        ui.heading("Diagnostik");
        if ui
            .add_enabled(
                self.diag_rx.is_none(),
                egui::Button::new("Diagnosa otomatis"),
            )
            .clicked()
        {
            self.start_diagnosis();
        }
        ui.label(
            "Diagnosa mencoba QUIC/HTTP-2 dan SNI kandidat berurutan, lalu menyimpan \
             kombinasi pertama yang lulus sebagai winner.",
        );
        ui.separator();
        // Filter level (F24): release menyembunyikan Debug secara
        // bawaan agar log jaringan tidak tenggelam log UI.
        ui.horizontal_wrapped(|ui| {
            ui.label("Level:");
            let mut changed = false;
            changed |= ui.checkbox(&mut self.log_filter.error, "Error").changed();
            changed |= ui
                .checkbox(&mut self.log_filter.warning, "Warning")
                .changed();
            changed |= ui.checkbox(&mut self.log_filter.info, "Info").changed();
            changed |= ui.checkbox(&mut self.log_filter.debug, "Debug").changed();
            if changed {
                self.diag_log_dirty = true;
            }
            ui.checkbox(&mut self.diag_autoscroll, "Gulir otomatis ke bawah");
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("Salin semua").clicked() {
                ui.ctx().copy_text(self.diag_log_text.clone());
                self.notice = Some("Log tersalin ke clipboard.".into());
            }
            if ui.button("Ekspor log").clicked() {
                self.export_log();
            }
        });
        if self.diag_log_dirty {
            self.diag_log_text = render_filtered(&self.log, &self.log_filter);
            self.diag_log_dirty = false;
        }
        // TextEdit multiline read-only: seleksi drag mengikuti
        // scroll, select-all mengambil seluruh log (temuan m4).
        let height = (ui.available_height() - 8.0).max(160.0);
        egui::ScrollArea::vertical()
            .stick_to_bottom(self.diag_autoscroll)
            .max_height(height)
            .show(ui, |ui| {
                let mut text = self.diag_log_text.clone();
                ui.add(
                    egui::TextEdit::multiline(&mut text)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .desired_rows(24),
                );
                if text != self.diag_log_text {
                    // Read-only: abaikan suntingan pengguna.
                    self.diag_log_dirty = true;
                }
            });
    }

    /// Ekspor log terfilter ke file teks (redaksi sudah berlaku di
    /// setiap baris sejak push_log). Tujuan: ~/Downloads bila ada,
    /// selain itu home. Path hasil ditampilkan.
    fn export_log(&mut self) {
        let text = render_filtered(&self.log, &self.log_filter);
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        let dir = home
            .as_ref()
            .map(|h| h.join("Downloads"))
            .filter(|d| d.is_dir())
            .or(home)
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        let path = dir.join(format!("usque-log-{}.txt", now_unix()));
        match std::fs::write(&path, text) {
            Ok(()) => {
                self.notice = Some(format!("Log diekspor ke {}", path.display()));
                self.push_log(format!("log diekspor ke {}", path.display()));
            }
            Err(e) => {
                self.push_log_error(format!("ekspor log gagal: {e}"));
                self.notice = Some(format!("Ekspor log gagal: {e}"));
            }
        }
    }

    fn ui_about(&mut self, ui: &mut egui::Ui) {
        ui.heading("Tentang");
        ui.label(format!("Usque GUI {}", env!("CARGO_PKG_VERSION")));
        ui.label("Core MASQUE: Diniboy1123/usque (MIT).");
        ui.label("Referensi UI: GeorgeXie2333/usque-app (MIT) — tampilan dan alur, ditulis ulang di Rust/egui.");
        ui.label("Bukan produk resmi Cloudflare. WARP adalah merek Cloudflare.");
        ui.label("Tanpa telemetri. Secret akun tidak pernah ditampilkan di UI atau log.");
    }

    fn sync_numeric_settings(&mut self) {
        if let Ok(v) = self.proxy_port_text.trim().parse() {
            self.settings.proxy_port = v;
        }
        if let Ok(v) = self.connect_port_text.trim().parse() {
            self.settings.connect_port = v;
        }
        if let Ok(v) = self.mtu_text.trim().parse() {
            self.settings.mtu = v;
        }
    }
}

#[cfg(test)]
mod startup_sync_tests {
    use super::*;

    #[test]
    fn startup_connected_mengadopsi_sesi_tun() {
        let mut app = UsqueApp::default();
        let keep = app.handle_tun_msg(TunMsg::StartupConnected {
            stage: "connected".into(),
            message: "TUN aktif".into(),
        });
        assert!(keep);
        assert_eq!(app.mode, Mode::Tun);
        assert!(matches!(
            app.state,
            usque_logic::State::Connected {
                mode: Mode::Tun,
                ..
            }
        ));
    }

    #[test]
    fn profile_switch_swaps_settings_and_persists_old() {
        let mut app = UsqueApp {
            store: migrate_legacy(Some(Settings::default()), true, 1),
            ..UsqueApp::default()
        };
        let alt = Settings {
            sni_bug: "vn-oc.ruangguru.com".into(),
            ..Settings::default()
        };
        let p2 = app.store.add_profile("Bug OC", "akun-utama", alt).unwrap();
        app.settings = app.store.active_profile().unwrap().settings.clone();
        // Ubah settings profil utama, lalu ganti profil: perubahan
        // tersimpan ke profil lama, settings kerja = profil baru.
        app.settings.sni_bug = "io.ruangguru.com".into();
        app.request_profile_switch(&p2.id);
        assert_eq!(app.settings.sni_bug, "vn-oc.ruangguru.com");
        assert_eq!(
            app.store.profile("profil-utama").unwrap().settings.sni_bug,
            "io.ruangguru.com"
        );
        assert!(app.switch_pending.is_none());
    }

    #[test]
    fn profile_switch_while_connected_asks_confirmation() {
        let mut app = UsqueApp {
            store: migrate_legacy(Some(Settings::default()), true, 1),
            ..UsqueApp::default()
        };
        let p2 = app
            .store
            .add_profile("Lain", "akun-utama", Settings::default())
            .unwrap();
        app.state = usque_logic::State::Connected {
            mode: Mode::Proxy,
            since_unix: 1,
        };
        app.request_profile_switch(&p2.id);
        assert_eq!(app.switch_pending.as_deref(), Some(p2.id.as_str()));
        // Profil aktif belum berubah sebelum konfirmasi.
        assert_eq!(app.store.active_profile().unwrap().id, "profil-utama");
    }

    fn zt_app() -> UsqueApp {
        let mut store = migrate_legacy(Some(Settings::default()), true, 1);
        let zt = store
            .add_account("zerotrust", AccountKind::ZeroTrust, 2)
            .unwrap();
        let p = store
            .add_profile(
                "zt",
                &zt.id,
                Settings {
                    sni_bug: "vn-oc.ruangguru.com".into(),
                    ..Settings::default()
                },
            )
            .unwrap();
        store.set_active(&p.id).unwrap();
        let mut app = UsqueApp {
            store,
            ..UsqueApp::default()
        };
        app.settings = app.store.active_profile().unwrap().settings.clone();
        app.zt_attempts = zt_attempt_snis(&app.settings.sni_bug, None);
        app.zt_endpoint = Some("162.159.197.3".into());
        app
    }

    #[test]
    fn zt_attempt_advances_on_handshake_failure() {
        let mut app = zt_app();
        // Urutan George: SNI bug dulu di endpoint 197.x.
        assert_eq!(
            app.zt_attempts,
            vec![
                "vn-oc.ruangguru.com".to_string(),
                "zt-masque.cloudflareclient.com".to_string()
            ]
        );
        let eff = app.effective_connect_settings();
        assert_eq!(eff.sni_bug, "vn-oc.ruangguru.com");
        assert_eq!(eff.endpoint_v4, "162.159.197.3");
        // Gagal handshake -> percobaan berikutnya SNI ZT.
        assert!(app.zt_advance_attempt(
            "connect_failed failed to dial connect-ip: tls: unknown certificate"
        ));
        assert_eq!(app.zt_attempt_idx, 1);
        let eff = app.effective_connect_settings();
        assert_eq!(eff.sni_bug, "zt-masque.cloudflareclient.com");
        // Percobaan habis: tidak lanjut, pesan akhir menyebut endpoint + SNI.
        assert!(!app.zt_advance_attempt("tls: unknown certificate"));
        let msg = app.connect_failure_notice("tls: unknown certificate");
        assert!(msg.contains("162.159.197.3"), "{msg}");
        assert!(msg.contains("vn-oc.ruangguru.com"), "{msg}");
        assert!(msg.contains("zt-masque.cloudflareclient.com"), "{msg}");
    }

    #[test]
    fn zt_winner_saved_on_success() {
        let mut app = zt_app();
        app.zt_save_winner();
        assert!(app.zt_winner_saved);
        let w = app.settings.winner.as_ref().unwrap();
        assert_eq!(w.endpoint, "162.159.197.3");
        assert_eq!(w.sni, "vn-oc.ruangguru.com");
        assert_eq!(app.settings.endpoint_v4, "162.159.197.3");
        let notice = app.notice.clone().unwrap();
        assert!(notice.contains("SNI bug"), "{notice}");
    }

    #[test]
    fn force_stop_unresponsive_escapes_disconnecting() {
        let mut app = zt_app();
        app.state = usque_logic::State::Disconnecting;
        app.disconnect_started = Some(Instant::now() - Duration::from_secs(31));
        // Status sibuk sesudah 30 dtk -> tombol Paksa berhenti.
        let keep = app.handle_tun_msg(TunMsg::StopTimeoutStatus {
            session_gone: false,
            cleanup_failed: None,
            detail: "helper sibuk: spawn".into(),
            unresponsive: false,
        });
        assert!(keep);
        assert!(app.force_stop_available);
        // Paksa berhenti: helper tidak menjawab -> Error, bukan stuck.
        let keep = app.handle_tun_msg(TunMsg::ForceStopResult {
            outcome: ForceStopOutcome::Unresponsive {
                detail: "helper tidak membalas dalam 30 detik".into(),
            },
        });
        assert!(!keep);
        assert!(matches!(
            app.state,
            usque_logic::State::Error {
                stage: usque_logic::Stage::Helper,
                ..
            }
        ));
        assert!(app
            .notice
            .as_deref()
            .unwrap_or_default()
            .contains("systemctl restart usque-helper"));
    }

    #[test]
    fn force_stop_gone_disconnects() {
        let mut app = zt_app();
        app.state = usque_logic::State::Disconnecting;
        let keep = app.handle_tun_msg(TunMsg::ForceStopResult {
            outcome: ForceStopOutcome::Gone {
                detail: "helper disconnected".into(),
            },
        });
        assert!(!keep);
        assert_eq!(app.state, usque_logic::State::Disconnected);
    }

    #[test]
    fn profile_switch_executes_after_disconnected() {
        // Temuan lapangan 11 Desember 2026: ganti profil saat sesi
        // TUN disconnecting stuck. Profil hanya berganti sesudah
        // Disconnected; disconnect berulang idempoten.
        let mut app = UsqueApp {
            store: migrate_legacy(Some(Settings::default()), true, 1),
            ..UsqueApp::default()
        };
        let p2 = app
            .store
            .add_profile("Lain", "akun-utama", Settings::default())
            .unwrap();
        app.state = usque_logic::State::Connected {
            mode: Mode::Tun,
            since_unix: 1,
        };
        // Konfirmasi putus: pending switch + Disconnecting.
        app.pending_profile_switch = Some(p2.id.clone());
        app.apply(Event::Disconnect);
        assert_eq!(app.state, usque_logic::State::Disconnecting);
        assert_eq!(app.store.active_profile().unwrap().id, "profil-utama");
        // Disconnect lagi: idempoten, tanpa transisi ditolak.
        app.disconnect();
        app.apply(Event::Disconnect);
        assert_eq!(app.state, usque_logic::State::Disconnecting);
        // Minta profil lain saat Disconnecting: yang terbaru menang.
        let p3 = app
            .store
            .add_profile("Ketiga", "akun-utama", Settings::default())
            .unwrap();
        app.request_profile_switch(&p3.id);
        assert_eq!(app.pending_profile_switch.as_deref(), Some(p3.id.as_str()));
        // Helper mengonfirmasi berhenti: switch dieksekusi.
        app.apply(Event::CleanupOk);
        assert_eq!(app.state, usque_logic::State::Disconnected);
        assert_eq!(app.store.active_profile().unwrap().id, p3.id);
        assert!(app.pending_profile_switch.is_none());
    }

    #[test]
    fn register_while_connected_does_not_touch_session() {
        // Register adalah operasi akun: state sesi tidak berubah
        // dan tidak ada transisi ditolak di log.
        let mut app = UsqueApp {
            store: migrate_legacy(Some(Settings::default()), true, 1),
            ..UsqueApp::default()
        };
        app.state = usque_logic::State::Connected {
            mode: Mode::Tun,
            since_unix: 1,
        };
        app.start_account_register(
            "akun-utama",
            IdentityMethod::ZeroTrust,
            Some("a.b.c".into()),
        );
        assert!(matches!(
            app.state,
            usque_logic::State::Connected {
                mode: Mode::Tun,
                ..
            }
        ));
        assert!(
            !app.log.iter().any(|e| e.text.contains("transisi ditolak")),
            "register saat Connected tidak boleh menolak transisi: {:?}",
            app.log.iter().map(|e| &e.text).collect::<Vec<_>>()
        );
        // Akun ZT yang register ulang ditandai belum enrolled.
        assert!(app.store.account("akun-utama").unwrap().needs_enrollment());
    }

    #[test]
    fn startup_cleanup_failed_masuk_state_cleanup_failed() {
        let mut app = UsqueApp::default();
        let keep = app.handle_tun_msg(TunMsg::StartupCleanupFailed {
            detail: "route sisa".into(),
        });
        assert!(!keep);
        assert!(matches!(
            app.state,
            usque_logic::State::CleanupFailed { .. }
        ));
    }

    #[test]
    fn startup_idle_tetap_disconnected() {
        let mut app = UsqueApp::default();
        let keep = app.handle_tun_msg(TunMsg::StartupIdle);
        assert!(!keep);
        assert!(matches!(app.state, usque_logic::State::Disconnected));
    }
}

#[cfg(test)]
mod system_proxy_state_tests {
    use super::*;
    use crate::system_proxy::CommandRunner;
    use std::sync::{Arc, Mutex};
    use usque_logic::CommandSpec;

    struct MockRunner {
        commands: Arc<Mutex<Vec<CommandSpec>>>,
    }

    impl CommandRunner for MockRunner {
        fn run(&mut self, command: &CommandSpec) -> Result<String, String> {
            self.commands.lock().unwrap().push(command.clone());
            Ok(
                match (
                    command.program.as_str(),
                    command.args.last().map(String::as_str),
                ) {
                    ("gsettings", Some("mode")) => "'none'\n".into(),
                    ("gsettings", Some("host")) => "''\n".into(),
                    ("gsettings", Some("port")) => "1080\n".into(),
                    ("kreadconfig6", Some("ProxyType")) => "0\n".into(),
                    _ => String::new(),
                },
            )
        }

        fn command_exists(&self, program: &str) -> bool {
            matches!(program, "gsettings" | "kwriteconfig6")
        }
    }

    fn app_with_mock(
        test_name: &str,
    ) -> (UsqueApp, Arc<Mutex<Vec<CommandSpec>>>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "usque-app-sysproxy-{}-{test_name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let backup = dir.join("system-proxy-backup.json");
        let commands = Arc::new(Mutex::new(Vec::new()));
        let mut app = UsqueApp {
            system_proxy: SystemProxyManager::new(
                Box::new(MockRunner {
                    commands: commands.clone(),
                }),
                backup.clone(),
            ),
            ..UsqueApp::default()
        };
        app.settings.system_proxy = true;
        app.settings.proxy_type = ProxyType::Socks5;
        app.settings.proxy_port = 1080;
        (app, commands, backup)
    }

    fn connected_proxy(app: &mut UsqueApp) {
        app.state = usque_logic::State::Connected {
            mode: Mode::Proxy,
            since_unix: 1,
        };
    }

    #[test]
    fn checked_while_disconnected_does_not_apply() {
        let (mut app, commands, backup) = app_with_mock("disconnected");
        app.sync_system_proxy();
        assert!(commands.lock().unwrap().is_empty());
        assert!(!backup.exists());
        assert!(!app.system_proxy.is_applied());
    }

    #[test]
    fn connected_and_checked_applies() {
        let (mut app, commands, backup) = app_with_mock("connected");
        connected_proxy(&mut app);
        app.sync_system_proxy();
        assert!(app.system_proxy.is_applied());
        assert!(backup.exists());
        assert!(commands
            .lock()
            .unwrap()
            .iter()
            .any(|c| c.args.contains(&"'manual'".to_string())));
    }

    #[test]
    fn disconnect_restores_system_proxy() {
        let (mut app, _commands, backup) = app_with_mock("disconnect");
        connected_proxy(&mut app);
        app.sync_system_proxy();
        assert!(app.system_proxy.is_applied());
        app.disconnect();
        assert!(matches!(app.state, usque_logic::State::Disconnected));
        assert!(!app.system_proxy.is_applied());
        assert!(!backup.exists());
    }

    #[test]
    fn uncheck_while_connected_restores() {
        let (mut app, _commands, backup) = app_with_mock("uncheck");
        connected_proxy(&mut app);
        app.sync_system_proxy();
        app.settings.system_proxy = false;
        app.sync_system_proxy();
        assert!(!app.system_proxy.is_applied());
        assert!(!backup.exists());
    }

    #[test]
    fn type_change_restarts_core_and_restores_old_fields() {
        let (mut app, _commands, backup) = app_with_mock("type-change");
        connected_proxy(&mut app);
        app.sync_system_proxy();
        assert!(app.system_proxy.is_applied());
        app.settings.proxy_type = ProxyType::Http;
        app.restart_proxy_core();
        // Restart meninggalkan Connected lama; proxy sistem lama sudah
        // di-restore oleh disconnect (core pengganti tidak ada di
        // lingkungan tes, jadi connect ulang berakhir Error jujur).
        assert!(!matches!(
            app.state,
            usque_logic::State::Connected {
                mode: Mode::Proxy,
                since_unix: 1
            }
        ));
        assert!(!app.system_proxy.is_applied());
        assert!(!backup.exists());
    }
}

#[cfg(test)]
mod tray_window_tests {
    use super::*;

    #[test]
    fn wizard_facts_and_finish() {
        let mut app = UsqueApp::default();
        // Fakta awal: mode Proxy selalu boleh lanjut dari Izin.
        let facts = app.wizard_facts();
        assert_eq!(facts.mode, Mode::Proxy);
        assert!(can_advance(WizardStep::Permissions, &facts));
        // TUN tanpa socket helper (lingkungan tes) tidak boleh lanjut.
        app.mode = Mode::Tun;
        let facts = app.wizard_facts();
        assert_eq!(
            can_advance(WizardStep::Permissions, &facts),
            facts.helper_available
        );
        // Finish menandai onboarding selesai dan menutup wizard.
        app.wizard_active = true;
        app.wizard_finish();
        assert!(!app.wizard_active);
        assert!(app.settings.onboarding_done);
        assert_eq!(app.wizard_step, WizardStep::Done);
    }

    #[test]
    fn wizard_goto_persists_step_and_terms_gate() {
        let mut app = UsqueApp::default();
        app.wizard_goto(WizardStep::Identity);
        assert_eq!(app.settings.wizard_step, WizardStep::Identity);
        // Gerbang Ketentuan keras: tanpa persetujuan, resume dari
        // Identity kembali ke Terms.
        let facts = app.wizard_facts();
        assert!(!facts.terms_accepted || can_advance(WizardStep::Terms, &facts));
        if !facts.terms_accepted {
            assert_eq!(
                resolve_resume_step(WizardStep::Identity, &facts),
                WizardStep::Terms
            );
        }
        // Fase identitas awal mengikuti akun tersimpan.
        assert_eq!(app.identity_phase, identity_initial_phase(&facts));
    }

    #[test]
    fn rerun_wizard_resets_onboarding_and_shows_intro() {
        let mut app = UsqueApp::default();
        app.settings.onboarding_done = true;
        app.settings.terms_accepted = true;
        app.settings.wizard_step = WizardStep::Done;
        app.settings.sni_bug = "vn-oc.ruangguru.com".into();
        app.wizard_active = false;
        app.uninstall_done = Some("uninstall selesai".into());
        app.rerun_wizard();
        assert!(app.wizard_active);
        assert_eq!(app.wizard_step, WizardStep::Intro);
        assert!(!app.settings.onboarding_done);
        assert!(!app.settings.terms_accepted);
        assert_eq!(app.settings.wizard_step, WizardStep::Intro);
        // Akun/pengaturan lain dipertahankan.
        assert_eq!(app.settings.sni_bug, "vn-oc.ruangguru.com");
        assert!(app.uninstall_done.is_none());
    }

    #[test]
    fn wizard_install_paths_none_without_package() {
        // Di lingkungan tes tidak ada skrip+dist paket yang cocok
        // relatif exe tes/cwd; fungsi harus jujur None, bukan panik.
        let _ = UsqueApp::wizard_install_paths();
    }

    #[test]
    fn tun_without_helper_offers_install_on_home() {
        // TUN dipilih, tidak ada sesi, socket helper belum ada:
        // layar utama menawarkan install (jalur user Proxy-dulu).
        assert!(UsqueApp::tun_needs_helper_install(Mode::Tun, false, false));
        // Socket ada: helper siap, tidak perlu tawaran install.
        assert!(!UsqueApp::tun_needs_helper_install(Mode::Tun, false, true));
        // Sesi aktif: jangan ganggu sesi yang berjalan.
        assert!(!UsqueApp::tun_needs_helper_install(Mode::Tun, true, false));
        // Mode Proxy tidak butuh helper.
        assert!(!UsqueApp::tun_needs_helper_install(
            Mode::Proxy,
            false,
            false
        ));
    }

    #[test]
    fn hide_show_toggle_window_hidden_and_log() {
        let ctx = egui::Context::default();
        let mut app = UsqueApp::default();
        assert!(!app.window_hidden);
        app.hide_window(&ctx);
        assert!(app.window_hidden);
        assert!(app
            .log
            .iter()
            .any(|l| l.text.contains("disembunyikan ke tray (minimize+hide)")));
        app.show_window(&ctx);
        assert!(!app.window_hidden);
        assert!(app
            .log
            .iter()
            .any(|l| l.text.contains("ditampilkan lagi dari tray")));
    }

    #[test]
    fn hide_x11_logs_unmap_and_backend_startup_log() {
        let ctx = egui::Context::default();
        let mut app = UsqueApp::with_backend_zt(
            BackendDecision {
                backend: WindowBackend::X11,
                force_x11_env: true,
            },
            None,
            None,
            None,
        );
        assert!(app.log.iter().any(|l| l.text.contains("backend XWayland")));
        app.hide_window(&ctx);
        assert!(app.window_hidden);
        // Di mesin tes tanpa X11, unmap langsung gagal dan fallback
        // Visible(false) yang tercatat; di mesin X11 tercatat unmap
        // langsung. Keduanya bukti jalur X11 dipilih.
        assert!(app.log.iter().any(|l| {
            l.text.contains("disembunyikan ke tray (unmap X11 langsung")
                || l.text
                    .contains("disembunyikan ke tray (Visible(false) fallback")
        }));
        // Log X/hide adalah Debug (F24): tersembunyi di filter release.
        assert!(app
            .log
            .iter()
            .filter(|l| l.text.contains("disembunyikan ke tray"))
            .all(|l| l.level == LogLevel::Debug));
        app.show_window(&ctx);
        assert!(!app.window_hidden);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn watchdog_three_trace_failures_start_reconnect_cycle() {
        // Sensitivitas bawaan Santai: 3 trace gagal beruntun
        // trafik rendah baru reconnect (bukan 2 seperti v0.1.4).
        let mut app = UsqueApp::default();
        app.store = ProfileStore::default();
        app.wizard_active = false;
        app.state = usque_logic::State::Connected {
            mode: Mode::Proxy,
            since_unix: 1,
        };
        app.mode = Mode::Proxy;
        let low = TrafficObservation {
            rx_avg_bps: Some(120),
            stall_secs: 0,
            hard_stall: false,
        };
        app.on_watchdog_health(false, low, true, Some(5000), "timeout".into());
        app.on_watchdog_health(false, low, true, Some(5000), "timeout".into());
        assert!(!app.watchdog_reconnecting);
        assert_eq!(app.watchdog.phase(), WatchdogPhase::Suspect);
        app.on_watchdog_health(false, low, true, Some(5000), "timeout".into());
        assert!(app.watchdog_reconnecting);
        assert!(app.watchdog_status.is_some());
        // Alasan keputusan tercatat di log Info.
        assert!(app.log.iter().any(|l| l
            .text
            .contains("keputusan reconnect (Santai): trace gagal 3x")));
        // Disconnect proxy sinkron selesai; poll berikutnya connect
        // percobaan (ditolak: belum ada akun) -> backoff, bukan loop.
        app.poll_watchdog();
        assert_eq!(app.watchdog.phase(), WatchdogPhase::Backoff);
        assert!(app.watchdog_backoff_until.is_some());
        // Batalkan di tengah backoff (user Putuskan): siklus berhenti.
        app.cancel_watchdog();
        assert!(!app.watchdog_reconnecting);
        assert_eq!(app.watchdog.phase(), WatchdogPhase::Healthy);
        assert!(app.watchdog_status.is_none());
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn watchdog_stall_needs_confirmation_and_healthy_traffic_vetoes() {
        let mut app = UsqueApp::default();
        app.store = ProfileStore::default();
        app.wizard_active = false;
        app.state = usque_logic::State::Connected {
            mode: Mode::Tun,
            since_unix: 1,
        };
        app.mode = Mode::Tun;
        // Trafik game mengalir: trace gagal diveto, tidak reconnect.
        let flowing = TrafficObservation {
            rx_avg_bps: Some(64 * 1024),
            stall_secs: 0,
            hard_stall: false,
        };
        for _ in 0..4 {
            app.on_watchdog_health(false, flowing, true, Some(5000), "timeout".into());
        }
        assert!(!app.watchdog_reconnecting);
        assert_eq!(app.watchdog.phase(), WatchdogPhase::Healthy);
        assert!(app
            .log
            .iter()
            .any(|l| l.text.contains("diveto trafik sehat")));
        // Stall 10 detik: trace gagal pertama belum reconnect,
        // trace konfirmasi gagal kedua baru reconnect.
        let stalled = TrafficObservation {
            rx_avg_bps: Some(10),
            stall_secs: 10,
            hard_stall: false,
        };
        app.on_watchdog_health(false, stalled, true, Some(5000), "timeout".into());
        assert!(!app.watchdog_reconnecting);
        app.on_watchdog_health(false, stalled, true, Some(5000), "timeout".into());
        assert!(app.watchdog_reconnecting);
        app.cancel_watchdog();
    }
}
