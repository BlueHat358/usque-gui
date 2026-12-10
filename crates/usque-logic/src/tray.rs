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

/// Rencana menyembunyikan jendela ke tray. `Visible(false)` saja adalah
/// no-op di winit Wayland (terbukti di CachyOS BlueHat, 10 Desember
/// 2026: X tidak bereaksi sama sekali), jadi minimize wajib
/// menyertainya; minimize bekerja di Wayland maupun X11.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HidePlan {
    pub cancel_close: bool,
    pub minimize: bool,
    pub set_visible_false: bool,
}

pub fn hide_plan() -> HidePlan {
    HidePlan {
        cancel_close: true,
        minimize: true,
        set_visible_false: true,
    }
}

/// Rencana menampilkan lagi jendela dari tray: lawan persis HidePlan
/// ditambah fokus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestorePlan {
    pub set_visible_true: bool,
    pub unminimize: bool,
    pub focus: bool,
}

pub fn restore_plan() -> RestorePlan {
    RestorePlan {
        set_visible_true: true,
        unminimize: true,
        focus: true,
    }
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
    fn hide_plan_minimizes_because_visible_false_is_noop_on_wayland() {
        let plan = hide_plan();
        assert!(plan.cancel_close);
        assert!(plan.minimize);
        assert!(plan.set_visible_false);
    }

    #[test]
    fn restore_plan_undoes_hide_and_focuses() {
        let plan = restore_plan();
        assert!(plan.set_visible_true);
        assert!(plan.unminimize);
        assert!(plan.focus);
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
