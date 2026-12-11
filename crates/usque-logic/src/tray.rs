//! Keputusan murni semantik tray (F19, M2.2) — keputusan BlueHat
//! 9 Desember 2026:
//! - Tombol X jendela: sembunyikan ke tray (proses + TUN/proxy tetap
//!   jalan); tanpa tray (tidak ada StatusNotifier host) X menutup
//!   proses seperti biasa dan daemon helper tetap persisten.
//! - Menu tray "Putuskan": stop TUN/proxy + cleanup, GUI tetap hidup.
//! - Menu tray "Stop & Keluar": ABSOLUT — putuskan + cleanup terverifikasi,
//!   baru keluar proses; cleanup gagal → jendela ditampilkan dengan
//!   error dan proses TIDAK keluar.
//!
//! Fungsi di sini murni atas [`State`] agar bisa diuji tanpa D-Bus.

use crate::state::State;

/// Jenis ikon tray menurut state GUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayIconKind {
    Connected,
    Disconnected,
    Busy,
    Error,
}

pub fn icon_kind(state: &State) -> TrayIconKind {
    match state {
        State::Connected { .. } => TrayIconKind::Connected,
        State::Disconnected => TrayIconKind::Disconnected,
        State::Registering | State::Connecting { .. } | State::Disconnecting => TrayIconKind::Busy,
        State::Error { .. } | State::CleanupFailed { .. } => TrayIconKind::Error,
    }
}

/// Yang terjadi saat pengguna menekan X jendela.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowCloseAction {
    /// Sembunyikan jendela ke tray; proses, TUN, dan proxy tetap jalan.
    HideToTray,
    /// Tray tidak tersedia: tutup proses (daemon helper tetap persisten,
    /// TUN yang berjalan diadopsi GUI berikutnya via sinkronisasi startup).
    ExitProcess,
}

pub fn on_window_close(tray_available: bool) -> WindowCloseAction {
    if tray_available {
        WindowCloseAction::HideToTray
    } else {
        WindowCloseAction::ExitProcess
    }
}

/// Backend jendela yang benar-benar dipakai proses GUI. Menentukan
/// cara hide-to-tray bekerja: `Visible(false)` meng-unmap jendela di
/// X11 (hilang dari taskbar/panel), tetapi no-op di winit Wayland
/// ("Not possible on Wayland", terbukti di CachyOS KDE Wayland
/// BlueHat 10 Desember 2026: X hanya minimize dan entri panel tetap
/// ada). Karena itu sesi Wayland yang punya XWayland menjalankan GUI
/// lewat backend X11 secara default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowBackend {
    X11,
    WaylandNative,
}

/// Hasil pemilihan backend sebelum `run_native`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackendDecision {
    pub backend: WindowBackend,
    /// true = hapus `WAYLAND_DISPLAY`/`WAYLAND_SOCKET` sebelum run_native (winit 0.30 memilih backend dari env itu, WINIT_UNIX_BACKEND sudah dihapus sejak 0.29).
    pub force_x11_env: bool,
}

/// Pilih backend dari ketersediaan display. `native_override` =
/// `USQUE_NATIVE_WAYLAND=1`: pengguna memaksa Wayland native walau
/// XWayland tersedia (hide memakai minimize, entri taskbar tetap ada).
pub fn choose_backend(
    wayland_display: bool,
    x11_display: bool,
    native_override: bool,
) -> BackendDecision {
    if native_override && wayland_display {
        return BackendDecision {
            backend: WindowBackend::WaylandNative,
            force_x11_env: false,
        };
    }
    if wayland_display && x11_display {
        // Sesi Wayland + XWayland: paksa X11 agar hide benar-benar
        // meng-unmap jendela dari taskbar/panel.
        return BackendDecision {
            backend: WindowBackend::X11,
            force_x11_env: true,
        };
    }
    if x11_display {
        return BackendDecision {
            backend: WindowBackend::X11,
            force_x11_env: false,
        };
    }
    // Wayland tanpa XWayland, atau tidak ada display terdeteksi:
    // native; rencana hide Wayland adalah superset yang aman.
    BackendDecision {
        backend: WindowBackend::WaylandNative,
        force_x11_env: false,
    }
}

/// Baris log startup untuk keputusan backend (ditampilkan di log GUI).
pub fn backend_log_id(decision: &BackendDecision) -> &'static str {
    match (decision.backend, decision.force_x11_env) {
        (WindowBackend::X11, true) => {
            "backend XWayland (WAYLAND_DISPLAY dihapus agar winit memilih X11): X menyembunyikan jendela ke tray (hilang dari panel)"
        }
        (WindowBackend::X11, false) => {
            "backend X11: X menyembunyikan jendela ke tray (hilang dari panel)"
        }
        (WindowBackend::WaylandNative, _) => {
            "backend Wayland native: X minimize ke tray, entri panel tetap ada (set_visible no-op di Wayland); hapus USQUE_NATIVE_WAYLAND / sediakan XWayland untuk hide penuh"
        }
    }
}

/// Rencana menyembunyikan jendela ke tray per backend. X11 cukup
/// `Visible(false)` (unmap: hilang dari taskbar/panel, tray Buka
/// menampilkannya lagi). Wayland native: `Visible(false)` no-op,
/// jadi minimize wajib menyertainya.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HidePlan {
    pub cancel_close: bool,
    pub minimize: bool,
    pub set_visible_false: bool,
}

pub fn hide_plan(backend: WindowBackend) -> HidePlan {
    HidePlan {
        cancel_close: true,
        minimize: backend == WindowBackend::WaylandNative,
        set_visible_false: true,
    }
}

/// Rencana menampilkan lagi jendela dari tray per backend: lawan
/// persis HidePlan ditambah fokus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestorePlan {
    pub set_visible_true: bool,
    pub unminimize: bool,
    pub focus: bool,
}

pub fn restore_plan(backend: WindowBackend) -> RestorePlan {
    RestorePlan {
        set_visible_true: true,
        unminimize: backend == WindowBackend::WaylandNative,
        focus: true,
    }
}

/// Apakah frame berkala (`request_repaint_after`) boleh dijadwalkan.
/// Saat jendela tersembunyi di tray, repaint berkala membuat
/// eframe me-swap buffer tiap frame dan XWayland/KWin me-remap
/// permukaan sesudah unmap x11rb — jendela muncul lagi (temuan m4).
/// Saat tersembunyi GUI murni event-driven: thread pekerja dan
/// callback tray membangunkan frame lewat `request_repaint`.
/// Saat terlihat, tick berkala hanya untuk pekerjaan yang memang
/// butuh polling tampilan (sesi TUN aktif, indikator trafik).
pub fn should_tick_periodic(window_hidden: bool, work_pending: bool) -> bool {
    !window_hidden && work_pending
}

/// Yang terjadi saat menu tray "Putuskan" dipilih.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisconnectAction {
    /// Mulai disconnect (termasuk retry cleanup dari CleanupFailed).
    StartDisconnect,
    /// Tidak ada yang perlu diputuskan.
    Noop,
}

pub fn on_tray_disconnect(state: &State) -> DisconnectAction {
    match state {
        State::Connected { .. } | State::Connecting { .. } | State::CleanupFailed { .. } => {
            DisconnectAction::StartDisconnect
        }
        State::Disconnected | State::Registering | State::Disconnecting | State::Error { .. } => {
            DisconnectAction::Noop
        }
    }
}

/// Yang terjadi saat menu tray "Stop & Keluar" dipilih.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitAction {
    /// Tidak ada sesi aktif yang perlu dibersihkan: keluar sekarang.
    QuitNow,
    /// Putuskan + cleanup dulu; keluar hanya bila cleanup bersih.
    DisconnectThenQuit,
}

pub fn on_tray_quit(state: &State) -> QuitAction {
    match state {
        State::Connected { .. }
        | State::Connecting { .. }
        | State::Disconnecting
        | State::CleanupFailed { .. } => QuitAction::DisconnectThenQuit,
        State::Disconnected | State::Registering | State::Error { .. } => QuitAction::QuitNow,
    }
}

/// Hasil akhir upaya keluar sesudah cleanup dicoba.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitOutcome {
    /// Cleanup bersih: proses boleh keluar.
    QuitNow,
    /// Cleanup gagal: tampilkan jendela dengan error, jangan keluar.
    ShowErrorKeepOpen,
}

pub fn on_quit_cleanup_result(clean: bool) -> QuitOutcome {
    if clean {
        QuitOutcome::QuitNow
    } else {
        QuitOutcome::ShowErrorKeepOpen
    }
}

/// Bolehkan proses keluar sekarang (sesudah disconnect yang diminta
/// menu Keluar)? Hanya state yang sudah bersih: Disconnected atau
/// Error (Error berarti cleanup sudah selesai). CleanupFailed tidak.
pub fn quit_may_proceed(state: &State) -> bool {
    matches!(state, State::Disconnected | State::Error { .. })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Mode, Stage};

    fn connected() -> State {
        State::Connected {
            mode: Mode::Tun,
            since_unix: 1,
        }
    }

    #[test]
    fn x_hides_to_tray_only_when_tray_available() {
        assert_eq!(on_window_close(true), WindowCloseAction::HideToTray);
        assert_eq!(on_window_close(false), WindowCloseAction::ExitProcess);
    }

    #[test]
    fn backend_wayland_plus_xwayland_forces_x11() {
        let d = choose_backend(true, true, false);
        assert_eq!(d.backend, WindowBackend::X11);
        assert!(d.force_x11_env);
    }

    #[test]
    fn backend_native_override_wins_over_xwayland() {
        let d = choose_backend(true, true, true);
        assert_eq!(d.backend, WindowBackend::WaylandNative);
        assert!(!d.force_x11_env);
    }

    #[test]
    fn backend_wayland_without_xwayland_stays_native() {
        let d = choose_backend(true, false, false);
        assert_eq!(d.backend, WindowBackend::WaylandNative);
        assert!(!d.force_x11_env);
    }

    #[test]
    fn backend_x11_only_needs_no_env() {
        let d = choose_backend(false, true, false);
        assert_eq!(d.backend, WindowBackend::X11);
        assert!(!d.force_x11_env);
        // Override tanpa Wayland tidak mengubah apa pun.
        let d = choose_backend(false, true, true);
        assert_eq!(d.backend, WindowBackend::X11);
        assert!(!d.force_x11_env);
    }

    #[test]
    fn backend_no_display_falls_back_native_superset() {
        let d = choose_backend(false, false, false);
        assert_eq!(d.backend, WindowBackend::WaylandNative);
        assert!(!d.force_x11_env);
    }

    #[test]
    fn hide_plan_x11_unmaps_without_minimize() {
        let plan = hide_plan(WindowBackend::X11);
        assert!(plan.cancel_close);
        assert!(!plan.minimize);
        assert!(plan.set_visible_false);
    }

    #[test]
    fn hide_plan_wayland_minimizes_because_visible_false_is_noop() {
        let plan = hide_plan(WindowBackend::WaylandNative);
        assert!(plan.cancel_close);
        assert!(plan.minimize);
        assert!(plan.set_visible_false);
    }

    #[test]
    fn restore_plan_per_backend() {
        let x11 = restore_plan(WindowBackend::X11);
        assert!(x11.set_visible_true);
        assert!(!x11.unminimize);
        assert!(x11.focus);
        let wl = restore_plan(WindowBackend::WaylandNative);
        assert!(wl.set_visible_true);
        assert!(wl.unminimize);
        assert!(wl.focus);
    }

    #[test]
    fn backend_log_names_consequence() {
        assert!(backend_log_id(&choose_backend(true, true, false)).contains("XWayland"));
        assert!(backend_log_id(&choose_backend(false, true, false)).contains("backend X11"));
        assert!(backend_log_id(&choose_backend(true, false, false)).contains("Wayland native"));
    }

    #[test]
    fn tray_disconnect_only_when_session_active() {
        assert_eq!(
            on_tray_disconnect(&connected()),
            DisconnectAction::StartDisconnect
        );
        assert_eq!(
            on_tray_disconnect(&State::Connecting { mode: Mode::Proxy }),
            DisconnectAction::StartDisconnect
        );
        assert_eq!(
            on_tray_disconnect(&State::CleanupFailed { detail: "x".into() }),
            DisconnectAction::StartDisconnect
        );
        assert_eq!(
            on_tray_disconnect(&State::Disconnected),
            DisconnectAction::Noop
        );
        assert_eq!(
            on_tray_disconnect(&State::Disconnecting),
            DisconnectAction::Noop
        );
    }

    #[test]
    fn periodic_tick_never_runs_while_hidden() {
        // Temuan m4: repaint berkala saat tersembunyi me-remap
        // jendela XWayland sesudah unmap.
        assert!(!should_tick_periodic(true, true));
        assert!(!should_tick_periodic(true, false));
        assert!(should_tick_periodic(false, true));
        assert!(!should_tick_periodic(false, false));
    }

    #[test]
    fn tray_quit_is_absolute() {
        assert_eq!(on_tray_quit(&connected()), QuitAction::DisconnectThenQuit);
        assert_eq!(
            on_tray_quit(&State::CleanupFailed { detail: "x".into() }),
            QuitAction::DisconnectThenQuit
        );
        assert_eq!(on_tray_quit(&State::Disconnected), QuitAction::QuitNow);
        assert_eq!(
            on_tray_quit(&State::Error {
                stage: Stage::Connect,
                detail: "x".into()
            }),
            QuitAction::QuitNow
        );
    }

    #[test]
    fn quit_blocked_until_cleanup_clean() {
        assert_eq!(on_quit_cleanup_result(true), QuitOutcome::QuitNow);
        assert_eq!(
            on_quit_cleanup_result(false),
            QuitOutcome::ShowErrorKeepOpen
        );
        assert!(quit_may_proceed(&State::Disconnected));
        assert!(!quit_may_proceed(&State::CleanupFailed {
            detail: "x".into()
        }));
        assert!(!quit_may_proceed(&connected()));
        assert!(!quit_may_proceed(&State::Disconnecting));
    }

    #[test]
    fn icon_kind_follows_state() {
        assert_eq!(icon_kind(&connected()), TrayIconKind::Connected);
        assert_eq!(icon_kind(&State::Disconnected), TrayIconKind::Disconnected);
        assert_eq!(
            icon_kind(&State::Connecting { mode: Mode::Tun }),
            TrayIconKind::Busy
        );
        assert_eq!(
            icon_kind(&State::CleanupFailed { detail: "x".into() }),
            TrayIconKind::Error
        );
    }
}
