//! Tray StatusNotifier (F19, M2.2) via ksni (murni Rust/D-Bus):
//! KDE/Wayland native, GNOME via extension AppIndicator.
//!
//! Semantik (keputusan BlueHat 9 Desember 2026, logika murni di
//! `usque_logic::tray`): X jendela menyembunyikan ke tray; menu
//! "Putuskan" stop + cleanup, GUI tetap hidup; menu "Stop & Keluar" absolut
//! (putuskan + cleanup terverifikasi, baru keluar). Tanpa
//! StatusNotifier host, spawn gagal → GUI jalan normal dan X menutup
//! proses seperti sebelumnya (daemon helper tetap persisten).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use eframe::egui;
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::StandardItem;
use ksni::{Icon, MenuItem, ToolTip, Tray};
use usque_logic::tray::TrayIconKind;

/// Perintah dari tray ke GUI (dieksekusi di thread GUI).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCmd {
    Show,
    ToggleShow,
    Connect,
    Disconnect,
    Quit,
}

struct UsqueTray {
    cmd_tx: Sender<TrayCmd>,
    icon: TrayIconKind,
    title: String,
    available: Arc<AtomicBool>,
    // Context egui untuk membangunkan event loop dari thread tray:
    // saat jendela minimized/hidden, timer repaint bisa berhenti,
    // tetapi request_repaint lintas thread tetap membangunkan GUI
    // agar perintah tray diproses.
    wake: Arc<Mutex<Option<egui::Context>>>,
}

impl UsqueTray {
    fn send(&self, cmd: TrayCmd) {
        let _ = self.cmd_tx.send(cmd);
        if let Ok(guard) = self.wake.lock() {
            if let Some(ctx) = guard.as_ref() {
                ctx.request_repaint();
            }
        }
    }
}

/// Ikon lingkaran 22×22 digambar dari kode (tanpa aset eksternal),
/// warna mengikuti state: hijau terhubung, abu terputus, kuning
/// sibuk, merah error.
fn icon_pixmap(kind: TrayIconKind) -> Vec<Icon> {
    let (r, g, b): (u8, u8, u8) = match kind {
        TrayIconKind::Connected => (46, 204, 113),
        TrayIconKind::Disconnected => (149, 165, 166),
        TrayIconKind::Busy => (241, 196, 15),
        TrayIconKind::Error => (231, 76, 60),
    };
    const SIZE: i32 = 22;
    let mut data = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x - SIZE / 2;
            let dy = y - SIZE / 2;
            let dist2 = dx * dx + dy * dy;
            if dist2 <= 100 {
                data.extend_from_slice(&[255, r, g, b]);
            } else if dist2 <= 121 {
                // Tepi lebih gelap agar lingkaran terbaca di panel terang.
                data.extend_from_slice(&[255, r / 2, g / 2, b / 2]);
            } else {
                data.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    vec![Icon {
        width: SIZE,
        height: SIZE,
        data,
    }]
}

impl Tray for UsqueTray {
    fn id(&self) -> String {
        "usque-gui".into()
    }

    fn title(&self) -> String {
        self.title.clone()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        icon_pixmap(self.icon)
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: self.title.clone(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        // Klik ikon tray = toggle tampil/sembunyi, seperti Throne:
        // jendela tampil -> sembunyi, tersembunyi -> tampil lagi.
        self.send(TrayCmd::ToggleShow);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            StandardItem {
                label: "Buka".into(),
                activate: Box::new(|t: &mut Self| t.send(TrayCmd::Show)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Hubungkan".into(),
                // Hanya relevan saat terputus/error; saat sesi aktif
                // atau sibuk menu dinonaktifkan.
                enabled: matches!(self.icon, TrayIconKind::Disconnected | TrayIconKind::Error),
                activate: Box::new(|t: &mut Self| t.send(TrayCmd::Connect)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Putuskan".into(),
                // Hanya relevan saat ada sesi aktif; saat terputus
                // menu dinonaktifkan agar tidak membingungkan.
                enabled: self.icon != TrayIconKind::Disconnected,
                activate: Box::new(|t: &mut Self| t.send(TrayCmd::Disconnect)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                // Satu aksi: stop + cleanup terverifikasi, lalu keluar.
                label: "Stop & Keluar".into(),
                activate: Box::new(|t: &mut Self| t.send(TrayCmd::Quit)),
                ..Default::default()
            }
            .into(),
        ]
    }

    fn watcher_online(&self) {
        self.available.store(true, Ordering::SeqCst);
    }

    fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
        self.available.store(false, Ordering::SeqCst);
        // Tetap hidup: watcher bisa kembali; GUI memperlakukan tray
        // sebagai tidak tersedia selama offline.
        true
    }
}

/// Handle tray untuk GUI: polling perintah + update ikon/judul.
pub struct TrayHandle {
    handle: Handle<UsqueTray>,
    cmd_rx: Receiver<TrayCmd>,
    available: Arc<AtomicBool>,
    wake: Arc<Mutex<Option<egui::Context>>>,
    last_icon: TrayIconKind,
    last_title: String,
}

/// Spawn tray. Err bila D-Bus/StatusNotifier host tidak tersedia —
/// GUI degradasi jujur (X menutup proses, daemon tetap persisten).
pub fn spawn_tray() -> Result<TrayHandle, String> {
    let (cmd_tx, cmd_rx) = channel::<TrayCmd>();
    let available = Arc::new(AtomicBool::new(true));
    let wake: Arc<Mutex<Option<egui::Context>>> = Arc::new(Mutex::new(None));
    let tray = UsqueTray {
        cmd_tx,
        icon: TrayIconKind::Disconnected,
        title: "Usque — Terputus".into(),
        available: Arc::clone(&available),
        wake: Arc::clone(&wake),
    };
    let handle = tray
        .spawn()
        .map_err(|e| format!("tray StatusNotifier tidak tersedia: {e}"))?;
    Ok(TrayHandle {
        handle,
        cmd_rx,
        available,
        wake,
        last_icon: TrayIconKind::Disconnected,
        last_title: "Usque — Terputus".into(),
    })
}

impl TrayHandle {
    pub fn available(&self) -> bool {
        self.available.load(Ordering::SeqCst)
    }

    pub fn poll_cmd(&self) -> Option<TrayCmd> {
        self.cmd_rx.try_recv().ok()
    }

    /// Pasang Context egui agar callback tray bisa membangunkan event
    /// loop GUI (dipanggil sekali dari frame pertama).
    pub fn set_wake_context(&self, ctx: egui::Context) {
        if let Ok(mut guard) = self.wake.lock() {
            *guard = Some(ctx);
        }
    }

    /// Perbarui ikon + judul bila berubah (dipanggil tiap frame GUI).
    pub fn update(&mut self, icon: TrayIconKind, title: String) {
        if icon == self.last_icon && title == self.last_title {
            return;
        }
        self.last_icon = icon;
        self.last_title = title.clone();
        self.handle.update(|t| {
            t.icon = icon;
            t.title = title;
        });
    }
}
