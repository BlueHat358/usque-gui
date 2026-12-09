use crate::core_proc::{run_once, CoreMsg, CoreProc};
use crate::paths;
use crate::trace_client::fetch_trace_via_socks;
use eframe::egui;
use std::sync::mpsc::Receiver;
use std::time::{SystemTime, UNIX_EPOCH};
use usque_logic::core_args::{build_attempt_socks_args, build_register_args, build_socks_args};
use usque_logic::{
    parse_status_line, plan_attempts, redact_secrets, transition, Event, Mode, Settings,
    StatusKind, TraceInfo, Transport, Winner,
};

#[derive(PartialEq, Clone, Copy)]
enum Screen {
    Home,
    Proxy,
    Settings,
    Diagnostics,
    About,
}

pub struct UsqueApp {
    state: usque_logic::State,
    settings: Settings,
    screen: Screen,
    mode: Mode,
    core: Option<CoreProc>,
    core_rx: Option<Receiver<CoreMsg>>,
    register_rx: Option<Receiver<Result<String, String>>>,
    trace_rx: Option<Receiver<Result<TraceInfo, String>>>,
    trace: Option<TraceInfo>,
    diag_rx: Option<Receiver<DiagMsg>>,
    log: Vec<String>,
    notice: Option<String>,
    // field teks untuk settings numerik
    proxy_port_text: String,
    connect_port_text: String,
    mtu_text: String,
}

enum DiagMsg {
    Log(String),
    Done(Option<Winner>),
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Default for UsqueApp {
    fn default() -> Self {
        let settings = load_settings();
        UsqueApp {
            state: usque_logic::State::Disconnected,
            proxy_port_text: settings.proxy_port.to_string(),
            connect_port_text: settings.connect_port.to_string(),
            mtu_text: settings.mtu.to_string(),
            settings,
            screen: Screen::Home,
            mode: Mode::Proxy,
            core: None,
            core_rx: None,
            register_rx: None,
            trace_rx: None,
            trace: None,
            diag_rx: None,
            log: Vec::new(),
            notice: None,
        }
    }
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

impl UsqueApp {
    fn push_log(&mut self, line: String) {
        self.log.push(redact_secrets(&line));
        if self.log.len() > 500 {
            self.log.drain(..100);
        }
    }

    fn apply(&mut self, event: Event) {
        match transition(&self.state, &event) {
            Ok(next) => self.state = next,
            Err(e) => self.push_log(format!("transisi ditolak: {e}")),
        }
    }

    fn registered(&self) -> bool {
        paths::warp_config_path().exists()
    }

    fn start_register(&mut self) {
        let dir = paths::config_dir();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.notice = Some(format!("Gagal membuat folder config: {e}"));
            return;
        }
        self.apply(Event::StartRegister);
        self.register_rx = Some(run_once(
            paths::core_binary(),
            paths::warp_config_path(),
            build_register_args(),
        ));
        self.push_log("register: menjalankan core register…".into());
    }

    fn connect(&mut self) {
        if let Err(e) = self.settings.validate() {
            self.notice = Some(format!("Settings tidak valid: {e}"));
            return;
        }
        if !self.registered() {
            self.notice = Some("Belum ada akun WARP. Tekan Register dulu.".into());
            return;
        }
        match self.mode {
            Mode::Tun => {
                // Jujur: TUN GUI penuh adalah M2 (helper polkit).
                self.notice = Some(
                    "Mode VPN (TUN) menunggu helper M2. Untuk sekarang pakai mode Proxy, \
                     atau TUN manual lewat skrip 2-tun.sh."
                        .into(),
                );
            }
            Mode::Proxy => {
                self.apply(Event::Connect(Mode::Proxy));
                let args = build_socks_args(&self.settings);
                match CoreProc::spawn(&paths::core_binary(), &paths::warp_config_path(), &args) {
                    Ok((proc, rx)) => {
                        self.core = Some(proc);
                        self.core_rx = Some(rx);
                        self.push_log(format!("core socks jalan: {}", args.join(" ")));
                    }
                    Err(e) => {
                        self.apply(Event::CoreError(e.clone()));
                        self.notice = Some(e);
                    }
                }
            }
        }
    }

    fn disconnect(&mut self) {
        self.apply(Event::Disconnect);
        if let Some(mut core) = self.core.take() {
            core.stop();
        }
        self.core_rx = None;
        self.trace = None;
        self.apply(Event::CoreStopped);
        self.push_log("core dihentikan".into());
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
        let endpoint = self.settings.endpoint_v4.clone();
        let (tx, rx) = std::sync::mpsc::channel::<DiagMsg>();
        self.diag_rx = Some(rx);
        self.push_log("diagnosa otomatis dimulai…".into());
        std::thread::spawn(move || {
            let plan = plan_attempts(&endpoint, &candidates);
            let mut winner = None;
            for (i, attempt) in plan.iter().enumerate() {
                let local_port = 11081 + i as u16;
                let _ = tx.send(DiagMsg::Log(format!("mencoba {}", attempt.label_id())));
                if attempt_passes(attempt, local_port) {
                    let _ = tx.send(DiagMsg::Log(format!("LULUS: {}", attempt.label_id())));
                    winner = Some(attempt.to_winner());
                    break;
                }
            }
            let _ = tx.send(DiagMsg::Done(winner));
        });
    }

    fn poll_channels(&mut self, ctx: &egui::Context) {
        let mut request_repaint = false;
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
                                    self.trace_rx =
                                        Some(fetch_trace_via_socks(self.settings.proxy_port));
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
                                    self.apply(Event::CoreError(detail));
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
                            self.apply(Event::CoreError("core berhenti".into()));
                        }
                    }
                }
            }
            if keep {
                self.core_rx = Some(rx);
            }
        }
        if let Some(rx) = self.trace_rx.take() {
            match rx.try_recv() {
                Ok(result) => {
                    request_repaint = true;
                    match result {
                        Ok(info) => {
                            if info.warp.is_warp() {
                                self.push_log(format!(
                                    "verifikasi WARP: warp aktif, egress {} ({})",
                                    info.ip.as_deref().unwrap_or("?"),
                                    info.loc.as_deref().unwrap_or("?")
                                ));
                                self.trace = Some(info);
                            } else {
                                self.apply(Event::TraceFailed(
                                    "trace menunjukkan warp tidak aktif".into(),
                                ));
                                self.disconnect_core_only();
                            }
                        }
                        Err(e) => {
                            self.apply(Event::TraceFailed(e));
                            self.disconnect_core_only();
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
                    match result {
                        Ok(_) => {
                            set_config_permissions();
                            self.apply(Event::RegisterOk);
                            self.notice = Some("Akun WARP terdaftar.".into());
                        }
                        Err(e) => self.apply(Event::RegisterErr(redact_secrets(&e))),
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
                                self.settings.winner = Some(w);
                                save_settings(&self.settings);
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
                self.apply(Event::CoreError("core berhenti tak terduga".into()));
            }
        }
        if request_repaint {
            ctx.request_repaint();
        }
    }

    fn disconnect_core_only(&mut self) {
        if let Some(mut core) = self.core.take() {
            core.stop();
        }
        self.core_rx = None;
    }
}

fn attempt_passes(attempt: &usque_logic::Attempt, local_port: u16) -> bool {
    let args = build_attempt_socks_args(attempt, local_port);
    let Ok((mut proc, rx)) =
        CoreProc::spawn(&paths::core_binary(), &paths::warp_config_path(), &args)
    else {
        return false;
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(25);
    let mut passed = false;
    while std::time::Instant::now() < deadline {
        match rx.recv_timeout(std::time::Duration::from_millis(250)) {
            Ok(CoreMsg::Line(line)) => {
                if let Some(ev) = parse_status_line(&line) {
                    if ev.kind() == StatusKind::Connected {
                        passed = true;
                        break;
                    }
                    if ev.kind() == StatusKind::Error {
                        break;
                    }
                }
            }
            Ok(CoreMsg::Exited) => break,
            Err(_) => {}
        }
    }
    proc.stop();
    passed
}

#[cfg(unix)]
fn set_config_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let path = paths::warp_config_path();
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    let _ = std::fs::set_permissions(paths::config_dir(), std::fs::Permissions::from_mode(0o700));
}

#[cfg(not(unix))]
fn set_config_permissions() {}

impl eframe::App for UsqueApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_channels(ctx);
        egui::SidePanel::left("nav")
            .resizable(false)
            .show(ctx, |ui| {
                ui.heading("Usque");
                ui.label("WARP via MASQUE");
                ui.separator();
                ui.selectable_value(&mut self.screen, Screen::Home, "Beranda");
                ui.selectable_value(&mut self.screen, Screen::Proxy, "Proxy");
                ui.selectable_value(&mut self.screen, Screen::Settings, "Pengaturan");
                ui.selectable_value(&mut self.screen, Screen::Diagnostics, "Diagnostik");
                ui.selectable_value(&mut self.screen, Screen::About, "Tentang");
                ui.separator();
                ui.label(self.state.label_id());
            });
        egui::CentralPanel::default().show(ctx, |ui| {
            if let Some(notice) = self.notice.clone() {
                ui.horizontal(|ui| {
                    ui.label(notice);
                    if ui.button("Tutup").clicked() {
                        self.notice = None;
                    }
                });
                ui.separator();
            }
            match self.screen {
                Screen::Home => self.ui_home(ui),
                Screen::Proxy => self.ui_proxy(ui),
                Screen::Settings => self.ui_settings(ui),
                Screen::Diagnostics => self.ui_diagnostics(ui),
                Screen::About => self.ui_about(ui),
            }
        });
    }
}

impl UsqueApp {
    fn ui_home(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.heading(self.state.label_id());
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.mode, Mode::Proxy, "Proxy");
                ui.radio_value(&mut self.mode, Mode::Tun, "VPN (TUN)");
            });
            ui.add_space(12.0);
            let connected = matches!(
                self.state,
                usque_logic::State::Connected { .. } | usque_logic::State::Connecting { .. }
            );
            if connected {
                if ui
                    .add(egui::Button::new("Putuskan").min_size(egui::vec2(180.0, 48.0)))
                    .clicked()
                {
                    self.disconnect();
                }
            } else if ui
                .add(egui::Button::new("Hubungkan").min_size(egui::vec2(180.0, 48.0)))
                .clicked()
            {
                self.connect();
            }
            if !self.registered() {
                ui.add_space(8.0);
                if ui.button("Register akun WARP").clicked() {
                    self.start_register();
                }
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
        ui.label("Traffic: belum diukur di M1 (counter menyusul bersama status core).");
        if self.mode == Mode::Tun {
            ui.label("Mode TUN menunggu helper M2 (polkit + journal route/DNS).");
        }
    }

    fn ui_proxy(&mut self, ui: &mut egui::Ui) {
        ui.heading("Proxy lokal");
        ui.label(format!(
            "SOCKS5: {}:{}",
            self.settings.bind, self.settings.proxy_port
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
                    save_settings(&self.settings);
                    self.notice = Some("Pengaturan proxy tersimpan.".into());
                }
                Err(e) => self.notice = Some(e),
            }
        }
    }

    fn ui_settings(&mut self, ui: &mut egui::Ui) {
        ui.heading("Pengaturan lanjutan");
        ui.label("Transport:");
        ui.radio_value(
            &mut self.settings.transport,
            Transport::Auto,
            "Otomatis (diagnosa)",
        );
        ui.radio_value(
            &mut self.settings.transport,
            Transport::Quic,
            "QUIC (HTTP/3)",
        );
        ui.radio_value(
            &mut self.settings.transport,
            Transport::Http2,
            "HTTP/2 (TCP)",
        );
        ui.horizontal(|ui| {
            ui.label("SNI bug (kosong = default):");
            ui.text_edit_singleline(&mut self.settings.sni_bug);
        });
        ui.horizontal(|ui| {
            ui.label("Endpoint IPv4:");
            ui.text_edit_singleline(&mut self.settings.endpoint_v4);
        });
        ui.horizontal(|ui| {
            ui.label("Port koneksi:");
            ui.text_edit_singleline(&mut self.connect_port_text);
        });
        ui.horizontal(|ui| {
            ui.label("MTU:");
            ui.text_edit_singleline(&mut self.mtu_text);
        });
        ui.horizontal(|ui| {
            ui.label("DNS IPv4:");
            ui.text_edit_singleline(&mut self.settings.dns_v4);
        });
        ui.horizontal(|ui| {
            ui.label("DNS IPv6:");
            ui.text_edit_singleline(&mut self.settings.dns_v6);
        });
        if let Some(w) = &self.settings.winner {
            ui.label(format!(
                "Winner diagnosa: {:?} port {} endpoint {} SNI {}",
                w.transport,
                w.connect_port,
                w.endpoint,
                if w.sni.is_empty() { "default" } else { &w.sni }
            ));
        }
        if ui.button("Simpan pengaturan").clicked() {
            self.sync_numeric_settings();
            match self.settings.validate() {
                Ok(()) => {
                    save_settings(&self.settings);
                    self.notice = Some("Pengaturan tersimpan.".into());
                }
                Err(e) => self.notice = Some(e),
            }
        }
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
        egui::ScrollArea::vertical()
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for line in &self.log {
                    ui.monospace(line);
                }
            });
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
