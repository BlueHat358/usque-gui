//! Watchdog kesehatan koneksi + auto-reconnect (F26).
//!
//! Laporan lapangan BlueHat (15 Desember 2026): kadang status
//! Terhubung dan ada trafik kecil beberapa byte, tetapi web hanya
//! berputar tidak bisa internet; putuskan lalu hubungkan manual
//! memperbaikinya. Modul ini keputusan murninya: hasil trace
//! berkala + deteksi stall trafik + keadaan jaringan fisik masuk,
//! aksi reconnect/backoff/menyerah keluar. Eksekusi (trace,
//! disconnect, connect, timer) dilakukan GUI/thread pekerja.
//!
//! Aturan (dipercepat atas koreksi BlueHat: 20 dtk + 3 gagal
//! terlalu lama, user keburu reconnect manual):
//! - Trace tiap [`HEALTH_INTERVAL_SECS`] detik, timeout
//!   [`TRACE_TIMEOUT_SECS`] detik (penentu utama); 2 gagal
//!   beruntun -> reconnect (deteksi terburuk ±13 detik).
//! - Jalur cepat stall: sampler trafik 1 detik melihat tx
//!   bertambah tetapi rx nyaris nol selama [`STALL_WINDOW_SECS`]
//!   detik -> trace dijalankan saat itu juga; trace gagal ->
//!   reconnect segera (deteksi ±8 detik). Satu trace gagal sesaat
//!   tanpa stall tidak memicu reconnect (anti false-positive).
//! - Maksimum [`MAX_RECONNECT_ATTEMPTS`] percobaan beruntun dengan
//!   backoff antar percobaan 5/15/30/60 detik; warp aktif lagi
//!   mereset counter. Habis percobaan = berhenti, tidak loop.
//! - Jaringan fisik hilang (hotspot mati): reconnect ditunda dan
//!   kegagalan trace tidak menghabiskan jatah percobaan.

/// Selang health check trace saat Connected.
pub const HEALTH_INTERVAL_SECS: u64 = 5;
/// Timeout satu trace health check.
pub const TRACE_TIMEOUT_SECS: u64 = 3;
/// Maksimum percobaan reconnect beruntun sebelum menyerah.
pub const MAX_RECONNECT_ATTEMPTS: u32 = 5;
/// Jendela pengamatan stall trafik TUN.
pub const STALL_WINDOW_SECS: u64 = 5;
/// rx di bawah ini selama jendela stall dianggap nyaris nol.
pub const STALL_RX_MAX_BYTES: u64 = 1024;

/// Backoff sesudah percobaan ke-`attempt` gagal, sebelum percobaan
/// berikutnya: 5, 15, 30, lalu 60 detik.
pub fn backoff_secs(attempt: u32) -> u64 {
    match attempt {
        0 | 1 => 5,
        2 => 15,
        3 => 30,
        _ => 60,
    }
}

/// Stall trafik: ada yang dikirim (tx bertambah) tetapi hampir
/// tidak ada yang diterima (rx < 1 KB) selama jendela pengamatan.
/// Pola khas tunnel macet laporan lapangan: trafik kecil beberapa
/// byte, web hanya berputar.
pub fn is_traffic_stall(rx_delta: u64, tx_delta: u64) -> bool {
    tx_delta > 0 && rx_delta < STALL_RX_MAX_BYTES
}

/// Ada default route fisik (bukan lewat interface TUN) di isi
/// `/proc/net/route`? Hotspot mati menghilangkan default route
/// fisik; yang tersisa hanya route lewat TUN (atau tidak ada).
/// Kolom /proc/net/route: Iface Destination Gateway Flags ...
/// Destination 00000000 = default route.
pub fn has_physical_default_route(proc_net_route: &str, tun_iface: &str) -> bool {
    proc_net_route.lines().skip(1).any(|line| {
        let mut cols = line.split_whitespace();
        let iface = cols.next().unwrap_or("");
        let destination = cols.next().unwrap_or("");
        destination == "00000000" && iface != tun_iface && !iface.is_empty()
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchdogPhase {
    /// Trace terakhir sehat.
    Healthy,
    /// Trace gagal tetapi belum mencapai ambang reconnect.
    Suspect,
    /// Percobaan reconnect sedang berjalan (disconnect/connect).
    Reconnecting,
    /// Menunggu backoff sebelum percobaan berikutnya.
    Backoff,
    /// Percobaan habis; berhenti sampai user connect manual lagi.
    Exhausted,
}

/// Aksi yang harus dieksekusi GUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchdogAction {
    None,
    /// Putuskan sesi lalu hubungkan kembali (percobaan ke-N).
    StartReconnect {
        attempt: u32,
    },
    /// Tunggu backoff sebelum percobaan berikutnya.
    ScheduleBackoff {
        attempt: u32,
        delay_secs: u64,
    },
    /// Reconnect dibutuhkan tetapi jaringan fisik hilang: tunda,
    /// periksa lagi berkala, jatah percobaan tidak berkurang.
    WaitForNetwork,
    /// Percobaan habis: berhenti + pemberitahuan jelas ke user.
    Exhausted,
    /// Koneksi pulih (trace sehat sesudah suspect/reconnect).
    Recovered,
}

#[derive(Debug, Clone)]
pub struct Watchdog {
    phase: WatchdogPhase,
    consecutive_failures: u32,
    attempts: u32,
    physical_up: bool,
    /// Reconnect sudah dibutuhkan tetapi tertunda jaringan fisik.
    reconnect_pending: bool,
    /// Stall terdeteksi pada kegagalan trace terakhir.
    last_stall: bool,
}

impl Default for Watchdog {
    fn default() -> Self {
        Self::new()
    }
}

impl Watchdog {
    pub fn new() -> Self {
        Watchdog {
            phase: WatchdogPhase::Healthy,
            consecutive_failures: 0,
            attempts: 0,
            physical_up: true,
            reconnect_pending: false,
            last_stall: false,
        }
    }

    pub fn phase(&self) -> WatchdogPhase {
        self.phase
    }

    pub fn attempts(&self) -> u32 {
        self.attempts
    }

    pub fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures
    }

    pub fn physical_up(&self) -> bool {
        self.physical_up
    }

    /// Reset penuh (sesi baru dari connect manual user).
    pub fn reset(&mut self) {
        *self = Watchdog::new();
    }

    /// User membatalkan (Putuskan manual, ganti profil, uninstall,
    /// toggle mati): watchdog berhenti mengejar reconnect. Counter
    /// direset agar sesi berikutnya mulai bersih.
    pub fn user_cancel(&mut self) {
        self.reset();
    }

    fn threshold_reached(&self) -> bool {
        self.consecutive_failures >= 2 || (self.consecutive_failures >= 1 && self.last_stall)
    }

    /// Hasil satu health check trace. `stall` hanya bermakna mode
    /// TUN; mode Proxy selalu false (core tanpa counter).
    pub fn on_trace(&mut self, ok: bool, stall: bool) -> WatchdogAction {
        match self.phase {
            WatchdogPhase::Reconnecting | WatchdogPhase::Backoff | WatchdogPhase::Exhausted => {
                return WatchdogAction::None;
            }
            WatchdogPhase::Healthy | WatchdogPhase::Suspect => {}
        }
        if ok {
            let recovered = self.phase == WatchdogPhase::Suspect || self.reconnect_pending;
            self.consecutive_failures = 0;
            self.last_stall = false;
            self.reconnect_pending = false;
            self.phase = WatchdogPhase::Healthy;
            return if recovered {
                WatchdogAction::Recovered
            } else {
                WatchdogAction::None
            };
        }
        if !self.physical_up {
            // Hotspot/jaringan fisik mati: trace pasti gagal dan
            // reconnect tidak akan menolong. Jangan hitung kegagalan
            // ini dan jangan habiskan jatah percobaan.
            return WatchdogAction::WaitForNetwork;
        }
        self.consecutive_failures += 1;
        self.last_stall = stall;
        if self.threshold_reached() {
            self.reconnect_pending = true;
            return self.begin_attempt();
        }
        self.phase = WatchdogPhase::Suspect;
        WatchdogAction::None
    }

    /// Keadaan jaringan fisik berubah (default route fisik ada/
    /// hilang). Kembalinya jaringan melepas reconnect tertunda.
    pub fn on_physical_network(&mut self, up: bool) -> WatchdogAction {
        let changed = up != self.physical_up;
        self.physical_up = up;
        if !up {
            return if changed {
                WatchdogAction::WaitForNetwork
            } else {
                WatchdogAction::None
            };
        }
        if self.reconnect_pending
            && matches!(self.phase, WatchdogPhase::Healthy | WatchdogPhase::Suspect)
        {
            return self.begin_attempt();
        }
        if self.phase == WatchdogPhase::Backoff {
            // Backoff yang tertahan jaringan: GUI memeriksa ulang
            // lewat on_backoff_elapsed; di sini cukup beri tahu
            // jaringan kembali agar timer backoff dinilai lagi.
            return WatchdogAction::None;
        }
        WatchdogAction::None
    }

    fn begin_attempt(&mut self) -> WatchdogAction {
        if !self.physical_up {
            self.phase = WatchdogPhase::Suspect;
            return WatchdogAction::WaitForNetwork;
        }
        self.reconnect_pending = false;
        self.attempts += 1;
        self.phase = WatchdogPhase::Reconnecting;
        WatchdogAction::StartReconnect {
            attempt: self.attempts,
        }
    }

    /// Percobaan reconnect gagal (connect Error, trace verifikasi
    /// gagal, atau deadline percobaan lewat).
    pub fn on_reconnect_failed(&mut self) -> WatchdogAction {
        if self.phase != WatchdogPhase::Reconnecting {
            return WatchdogAction::None;
        }
        if self.attempts >= MAX_RECONNECT_ATTEMPTS {
            self.phase = WatchdogPhase::Exhausted;
            self.reconnect_pending = false;
            return WatchdogAction::Exhausted;
        }
        self.phase = WatchdogPhase::Backoff;
        WatchdogAction::ScheduleBackoff {
            attempt: self.attempts,
            delay_secs: backoff_secs(self.attempts),
        }
    }

    /// Timer backoff habis. Jaringan fisik masih hilang = tetap
    /// menunggu tanpa menghabiskan percobaan berikutnya.
    pub fn on_backoff_elapsed(&mut self) -> WatchdogAction {
        if self.phase != WatchdogPhase::Backoff {
            return WatchdogAction::None;
        }
        if !self.physical_up {
            return WatchdogAction::WaitForNetwork;
        }
        self.attempts += 1;
        self.phase = WatchdogPhase::Reconnecting;
        WatchdogAction::StartReconnect {
            attempt: self.attempts,
        }
    }

    /// Warp aktif lagi sesudah reconnect: semua counter reset.
    pub fn on_reconnect_succeeded(&mut self) -> WatchdogAction {
        let was_reconnecting = matches!(
            self.phase,
            WatchdogPhase::Reconnecting | WatchdogPhase::Backoff
        ) || self.attempts > 0;
        self.reset();
        if was_reconnecting {
            WatchdogAction::Recovered
        } else {
            WatchdogAction::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_consecutive_failures_trigger_reconnect() {
        // Interval 5 dtk + timeout 3 dtk: deteksi terburuk ±13 dtk.
        // Satu kegagalan sesaat tanpa stall tidak memicu reconnect
        // (anti false-positive).
        let mut w = Watchdog::new();
        assert_eq!(w.on_trace(false, false), WatchdogAction::None);
        assert_eq!(w.phase(), WatchdogPhase::Suspect);
        assert_eq!(
            w.on_trace(false, false),
            WatchdogAction::StartReconnect { attempt: 1 }
        );
        assert_eq!(w.phase(), WatchdogPhase::Reconnecting);
    }

    #[test]
    fn success_resets_failure_counter() {
        let mut w = Watchdog::new();
        w.on_trace(false, false);
        assert_eq!(w.on_trace(true, false), WatchdogAction::Recovered);
        assert_eq!(w.phase(), WatchdogPhase::Healthy);
        assert_eq!(w.consecutive_failures(), 0);
        // Satu kegagalan baru sesudah pulih belum reconnect.
        assert_eq!(w.on_trace(false, false), WatchdogAction::None);
    }

    #[test]
    fn stall_plus_one_failure_triggers_reconnect_immediately() {
        // Jalur cepat: stall 5 dtk memicu trace saat itu juga;
        // trace gagal -> reconnect segera (deteksi ±8 dtk).
        let mut w = Watchdog::new();
        assert_eq!(
            w.on_trace(false, true),
            WatchdogAction::StartReconnect { attempt: 1 }
        );
        assert_eq!(w.phase(), WatchdogPhase::Reconnecting);
    }

    #[test]
    fn stall_detection_window() {
        // tx jalan, rx nyaris nol = stall (pola laporan lapangan).
        assert!(is_traffic_stall(200, 50_000));
        assert!(is_traffic_stall(0, 1));
        // rx sehat bukan stall; tidak ada tx juga bukan stall
        // (idle wajar, trace yang menentukan).
        assert!(!is_traffic_stall(50_000, 50_000));
        assert!(!is_traffic_stall(0, 0));
        assert!(!is_traffic_stall(1024, 50_000));
    }

    #[test]
    fn physical_network_down_does_not_consume_attempts() {
        let mut w = Watchdog::new();
        assert_eq!(w.on_physical_network(false), WatchdogAction::WaitForNetwork);
        // Trace gagal berkali-kali saat hotspot mati: tidak dihitung.
        for _ in 0..5 {
            assert_eq!(w.on_trace(false, true), WatchdogAction::WaitForNetwork);
        }
        assert_eq!(w.consecutive_failures(), 0);
        assert_eq!(w.attempts(), 0);
        // Jaringan kembali: hitungan mulai dari nol lagi.
        assert_eq!(w.on_physical_network(true), WatchdogAction::None);
        assert_eq!(w.on_trace(false, false), WatchdogAction::None);
        assert_eq!(w.consecutive_failures(), 1);
    }

    #[test]
    fn reconnect_pending_released_when_network_returns() {
        let mut w = Watchdog::new();
        w.on_trace(false, false);
        // Jaringan hilang tepat sebelum ambang tercapai.
        w.on_physical_network(false);
        assert_eq!(w.on_trace(false, false), WatchdogAction::WaitForNetwork);
        assert_eq!(w.attempts(), 0);
        // Kegagalan kedua tidak terhitung saat jaringan mati,
        // jadi sesudah jaringan kembali perlu satu kegagalan lagi.
        w.on_physical_network(true);
        assert_eq!(
            w.on_trace(false, false),
            WatchdogAction::StartReconnect { attempt: 1 }
        );
    }

    #[test]
    fn backoff_sequence_and_exhaustion_after_five() {
        let mut w = Watchdog::new();
        w.on_trace(false, false);
        assert_eq!(
            w.on_trace(false, false),
            WatchdogAction::StartReconnect { attempt: 1 }
        );
        let delays = [5, 15, 30, 60];
        for (i, delay) in delays.iter().enumerate() {
            assert_eq!(
                w.on_reconnect_failed(),
                WatchdogAction::ScheduleBackoff {
                    attempt: i as u32 + 1,
                    delay_secs: *delay
                }
            );
            assert_eq!(w.phase(), WatchdogPhase::Backoff);
            assert_eq!(
                w.on_backoff_elapsed(),
                WatchdogAction::StartReconnect {
                    attempt: i as u32 + 2
                }
            );
        }
        // Percobaan kelima gagal = menyerah, tidak loop.
        assert_eq!(w.on_reconnect_failed(), WatchdogAction::Exhausted);
        assert_eq!(w.phase(), WatchdogPhase::Exhausted);
        assert_eq!(w.on_backoff_elapsed(), WatchdogAction::None);
        assert_eq!(w.on_trace(false, false), WatchdogAction::None);
    }

    #[test]
    fn backoff_held_while_physical_network_down() {
        let mut w = Watchdog::new();
        w.on_trace(false, true);
        assert_eq!(w.phase(), WatchdogPhase::Reconnecting);
        assert!(matches!(
            w.on_reconnect_failed(),
            WatchdogAction::ScheduleBackoff { .. }
        ));
        w.on_physical_network(false);
        // Backoff habis tetapi hotspot masih mati: percobaan
        // berikutnya tidak dihabiskan.
        assert_eq!(w.on_backoff_elapsed(), WatchdogAction::WaitForNetwork);
        assert_eq!(w.attempts(), 1);
        assert_eq!(w.phase(), WatchdogPhase::Backoff);
        w.on_physical_network(true);
        assert_eq!(
            w.on_backoff_elapsed(),
            WatchdogAction::StartReconnect { attempt: 2 }
        );
    }

    #[test]
    fn user_cancel_resets_everything() {
        let mut w = Watchdog::new();
        w.on_trace(false, false);
        w.on_trace(false, false);
        assert_eq!(w.phase(), WatchdogPhase::Reconnecting);
        w.on_reconnect_failed();
        assert_eq!(w.phase(), WatchdogPhase::Backoff);
        // User menekan Putuskan di tengah backoff.
        w.user_cancel();
        assert_eq!(w.phase(), WatchdogPhase::Healthy);
        assert_eq!(w.attempts(), 0);
        assert_eq!(w.consecutive_failures(), 0);
        assert_eq!(w.on_backoff_elapsed(), WatchdogAction::None);
    }

    #[test]
    fn reconnect_success_resets_attempts() {
        let mut w = Watchdog::new();
        w.on_trace(false, true);
        w.on_reconnect_failed();
        w.on_backoff_elapsed();
        assert_eq!(w.attempts(), 2);
        assert_eq!(w.on_reconnect_succeeded(), WatchdogAction::Recovered);
        assert_eq!(w.phase(), WatchdogPhase::Healthy);
        assert_eq!(w.attempts(), 0);
    }

    #[test]
    fn physical_default_route_parsing() {
        let with_physical = "Iface\tDestination\tGateway\tFlags\n\
            wlp2s0\t00000000\t0101A8C0\t0003\n\
            usque0\t00000000\t00000000\t0001\n";
        assert!(has_physical_default_route(with_physical, "usque0"));
        let tun_only = "Iface\tDestination\tGateway\tFlags\n\
            usque0\t00000000\t00000000\t0001\n\
            wlp2s0\t0001A8C0\t00000000\t0001\n";
        assert!(!has_physical_default_route(tun_only, "usque0"));
        assert!(!has_physical_default_route("", "usque0"));
    }
}
