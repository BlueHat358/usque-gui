//! Watchdog kesehatan koneksi + auto-reconnect (F26).
//!
//! Laporan lapangan BlueHat (15 Desember 2026): kadang status
//! Terhubung dan ada trafik kecil beberapa byte, tetapi web hanya
//! berputar tidak bisa internet; putuskan lalu hubungkan manual
//! memperbaikinya. Modul ini keputusan murninya: hasil trace
//! berkala + pengamatan trafik + keadaan jaringan fisik masuk,
//! aksi reconnect/backoff/menyerah keluar. Eksekusi (trace,
//! disconnect, connect, timer) dilakukan GUI/thread pekerja.
//!
//! Laporan lanjutan (31 Desember 2026): ambang awal terlalu
//! agresif di jaringan hotspot yang jitter — hampir selalu
//! reconnecting, termasuk di tengah game. Karena itu ada dua
//! sensitivitas:
//! - [`Sensitivity::Relaxed`] ("Santai", bawaan): reconnect hanya
//!   saat benar-benar macet. Trafik rx yang mengalir memveto
//!   kegagalan trace; trace berkala perlu 3 gagal beruntun dengan
//!   trafik rendah; jalur stall perlu stall 10 detik + 2 trace
//!   konfirmasi gagal; sesudah satu auto-reconnect ada cooldown
//!   5 menit yang hanya ditembus macet keras (rx nol total 15
//!   detik + tx bertambah + trace gagal).
//! - [`Sensitivity::Fast`] ("Cepat"): angka lama v0.1.4 — trace
//!   5 detik timeout 3 detik, 2 gagal beruntun atau stall 5 detik
//!   + 1 trace gagal langsung reconnect, tanpa veto/cooldown.
//!
//! Aturan bersama: maksimum [`MAX_RECONNECT_ATTEMPTS`] percobaan
//! beruntun dengan backoff 5/15/30/60 detik; warp aktif lagi
//! mereset counter percobaan; habis percobaan = berhenti, tidak
//! loop. Jaringan fisik hilang (hotspot mati): reconnect ditunda
//! dan kegagalan trace tidak menghabiskan jatah percobaan.

use crate::traffic::TrafficSample;
use serde::{Deserialize, Serialize};

/// Sensitivitas auto-reconnect (Pengaturan). Bawaan Santai:
/// store lama tanpa field ini terbaca Santai, sehingga pengguna
/// yang kena false-positive v0.1.4 langsung sembuh sesudah update
/// tanpa mengubah pengaturan apa pun.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Sensitivity {
    /// Angka longgar anti false-positive (bawaan).
    #[default]
    Relaxed,
    /// Angka lama v0.1.4 yang agresif.
    Fast,
}

impl Sensitivity {
    pub fn label_id(&self) -> &'static str {
        match self {
            Sensitivity::Relaxed => "Santai",
            Sensitivity::Fast => "Cepat",
        }
    }

    pub fn params(&self) -> WatchdogParams {
        match self {
            Sensitivity::Relaxed => WatchdogParams {
                health_interval_secs: 10,
                trace_timeout_secs: 5,
                failures_needed: 3,
                stall_window_secs: 10,
                stall_trace_failures_needed: 2,
                stall_confirm_gap_secs: 3,
                veto_rx_bps: Some(32 * 1024),
                cooldown_secs: 300,
            },
            Sensitivity::Fast => WatchdogParams {
                health_interval_secs: 5,
                trace_timeout_secs: 3,
                failures_needed: 2,
                stall_window_secs: 5,
                stall_trace_failures_needed: 1,
                stall_confirm_gap_secs: 2,
                veto_rx_bps: None,
                cooldown_secs: 0,
            },
        }
    }
}

/// Angka ambang satu sensitivitas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchdogParams {
    /// Selang health check trace berkala saat Connected.
    pub health_interval_secs: u64,
    /// Timeout satu trace health check.
    pub trace_timeout_secs: u64,
    /// Trace gagal beruntun (trafik rendah) untuk reconnect.
    pub failures_needed: u32,
    /// Stall trafik minimal untuk jalur cepat stall.
    pub stall_window_secs: u64,
    /// Trace gagal saat stall untuk reconnect jalur stall.
    pub stall_trace_failures_needed: u32,
    /// Jarak minimal antar trace pemicu stall (konfirmasi).
    pub stall_confirm_gap_secs: u64,
    /// rx rata-rata di atas ini = koneksi hidup, kegagalan trace
    /// diveto. None = tanpa veto (mode Cepat).
    pub veto_rx_bps: Option<u64>,
    /// Jeda minimal sesudah satu auto-reconnect sukses sebelum
    /// auto-reconnect berikutnya (macet keras menembusnya).
    /// 0 = tanpa cooldown (mode Cepat).
    pub cooldown_secs: u64,
}

/// Maksimum percobaan reconnect beruntun sebelum menyerah.
pub const MAX_RECONNECT_ATTEMPTS: u32 = 5;
/// rx di bawah ini selama jendela stall dianggap nyaris nol.
pub const STALL_RX_MAX_BYTES: u64 = 1024;
/// Jendela rata-rata rx untuk veto trafik sehat.
pub const VETO_WINDOW_SECS: u64 = 10;
/// rx nol total selama ini (+ tx bertambah + trace gagal) =
/// macet keras yang menembus cooldown.
pub const HARD_STALL_SECS: u64 = 15;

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

/// Pengamatan trafik TUN pada saat trace dijalankan, dihitung
/// thread pekerja dari sampel counter 1 detik. Mode Proxy tidak
/// punya counter: semua None/0/false, keputusan murni dari trace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TrafficObservation {
    /// rx rata-rata byte/detik selama [`VETO_WINDOW_SECS`] detik
    /// terakhir; None bila riwayat sampel belum cukup / mode Proxy.
    pub rx_avg_bps: Option<u64>,
    /// Sudah berapa detik stall berlangsung (tx bertambah, rx
    /// nyaris nol); 0 = tidak stall.
    pub stall_secs: u64,
    /// rx nol total selama [`HARD_STALL_SECS`] detik + tx
    /// bertambah.
    pub hard_stall: bool,
}

/// rx rata-rata byte/detik selama `window_secs` terakhir dari
/// sampel terurut waktu. None bila rentang sampel belum mencapai
/// jendela (kurang 1 detik toleransi) — veto tidak boleh menebak.
pub fn rx_avg_bps(samples: &[TrafficSample], window_secs: u64) -> Option<u64> {
    let newest = samples.last()?;
    let window_ms = window_secs * 1000;
    let old = samples
        .iter()
        .rev()
        .find(|s| newest.at_ms.saturating_sub(s.at_ms) >= window_ms - 500)?;
    let span_ms = newest.at_ms.saturating_sub(old.at_ms);
    if span_ms == 0 {
        return None;
    }
    Some(newest.rx_bytes.saturating_sub(old.rx_bytes) * 1000 / span_ms)
}

/// Durasi stall yang sedang berlangsung: rentang terpanjang
/// berakhir di sampel terbaru dengan rx kumulatif nyaris nol
/// (< [`STALL_RX_MAX_BYTES`]) dan tx bertambah. 0 bila tidak ada.
pub fn stall_duration_secs(samples: &[TrafficSample]) -> u64 {
    let Some(newest) = samples.last() else {
        return 0;
    };
    let mut stall_ms = 0;
    for old in samples.iter().rev().skip(1) {
        let rx_delta = newest.rx_bytes.saturating_sub(old.rx_bytes);
        let tx_delta = newest.tx_bytes.saturating_sub(old.tx_bytes);
        if is_traffic_stall(rx_delta, tx_delta) {
            stall_ms = newest.at_ms.saturating_sub(old.at_ms);
        } else if rx_delta >= STALL_RX_MAX_BYTES {
            // Lebih jauh ke belakang rx kumulatif hanya bertambah.
            break;
        }
    }
    stall_ms / 1000
}

/// Macet keras: rx nol total selama [`HARD_STALL_SECS`] detik dan
/// tx bertambah dalam rentang itu.
pub fn is_hard_stall(samples: &[TrafficSample]) -> bool {
    let Some(newest) = samples.last() else {
        return false;
    };
    let window_ms = HARD_STALL_SECS * 1000;
    samples.iter().rev().any(|old| {
        newest.at_ms.saturating_sub(old.at_ms) >= window_ms - 500
            && newest.rx_bytes == old.rx_bytes
            && newest.tx_bytes > old.tx_bytes
    })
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
    /// Trace terakhir sehat / trafik memveto kegagalan.
    Healthy,
    /// Trace gagal tetapi belum mencapai ambang reconnect, atau
    /// ambang tercapai tetapi tertahan cooldown.
    Suspect,
    /// Percobaan reconnect sedang berjalan (disconnect/connect).
    Reconnecting,
    /// Menunggu backoff sebelum percobaan berikutnya.
    Backoff,
    /// Percobaan habis; berhenti sampai user connect manual lagi.
    Exhausted,
}

/// Alasan satu keputusan reconnect, untuk log Info agar
/// false-positive bisa didiagnosis dari log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconnectReason {
    /// Trace gagal beruntun saat keputusan diambil.
    pub failures: u32,
    /// rx rata-rata 10 detik terakhir (byte/detik), bila ada.
    pub rx_avg_bps: Option<u64>,
    /// Durasi stall trafik saat keputusan diambil (detik).
    pub stall_secs: u64,
    /// Keputusan menembus cooldown karena macet keras.
    pub hard_stall: bool,
}

impl ReconnectReason {
    pub fn describe_id(&self) -> String {
        let rx = match self.rx_avg_bps {
            Some(bps) => format!("rx rata-rata {bps} B/dtk"),
            None => "rx rata-rata tidak diketahui".to_string(),
        };
        let mut text = format!(
            "trace gagal {}x beruntun, {rx}, stall {} detik",
            self.failures, self.stall_secs
        );
        if self.hard_stall {
            text.push_str(", macet keras (rx nol total)");
        }
        text
    }
}

/// Aksi yang harus dieksekusi GUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchdogAction {
    None,
    /// Putuskan sesi lalu hubungkan kembali (percobaan ke-N).
    StartReconnect {
        attempt: u32,
        reason: ReconnectReason,
    },
    /// Tunggu backoff sebelum percobaan berikutnya.
    ScheduleBackoff {
        attempt: u32,
        delay_secs: u64,
    },
    /// Reconnect dibutuhkan tetapi jaringan fisik hilang: tunda,
    /// periksa lagi berkala, jatah percobaan tidak berkurang.
    WaitForNetwork,
    /// Ambang reconnect tercapai tetapi cooldown sesudah
    /// auto-reconnect sebelumnya belum habis dan bukan macet
    /// keras. Dikeluarkan sekali per episode.
    CooldownHeld {
        remaining_secs: u64,
    },
    /// Kegagalan trace diveto trafik rx yang mengalir: koneksi
    /// dianggap hidup, counter gagal direset.
    Vetoed {
        rx_avg_bps: u64,
    },
    /// Percobaan habis: berhenti + pemberitahuan jelas ke user.
    Exhausted,
    /// Koneksi pulih (trace sehat sesudah suspect/reconnect).
    Recovered,
}

#[derive(Debug, Clone)]
pub struct Watchdog {
    sensitivity: Sensitivity,
    phase: WatchdogPhase,
    consecutive_failures: u32,
    stall_failures: u32,
    attempts: u32,
    physical_up: bool,
    /// Reconnect sudah dibutuhkan tetapi tertunda jaringan fisik.
    reconnect_pending: bool,
    /// Alasan reconnect tertunda (untuk log saat dilepas).
    pending_reason: Option<ReconnectReason>,
    /// Waktu monoton (detik) auto-reconnect terakhir sukses;
    /// awal cooldown. Bertahan melewati reset sesi: cooldown
    /// memang harus tetap berlaku sesudah reconnect sukses.
    last_reconnect_at: Option<u64>,
    /// CooldownHeld sudah dilaporkan pada episode ini.
    cooldown_notice_sent: bool,
}

impl Default for Watchdog {
    fn default() -> Self {
        Self::new()
    }
}

impl Watchdog {
    pub fn new() -> Self {
        Self::with_sensitivity(Sensitivity::default())
    }

    pub fn with_sensitivity(sensitivity: Sensitivity) -> Self {
        Watchdog {
            sensitivity,
            phase: WatchdogPhase::Healthy,
            consecutive_failures: 0,
            stall_failures: 0,
            attempts: 0,
            physical_up: true,
            reconnect_pending: false,
            pending_reason: None,
            last_reconnect_at: None,
            cooldown_notice_sent: false,
        }
    }

    pub fn sensitivity(&self) -> Sensitivity {
        self.sensitivity
    }

    pub fn params(&self) -> WatchdogParams {
        self.sensitivity.params()
    }

    /// Ganti sensitivitas (Pengaturan): counter episode berjalan
    /// direset agar ambang lama tidak terbawa, cooldown dipertahankan.
    pub fn set_sensitivity(&mut self, sensitivity: Sensitivity) {
        if sensitivity != self.sensitivity {
            self.sensitivity = sensitivity;
            self.reset_episode();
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

    fn reset_episode(&mut self) {
        self.phase = WatchdogPhase::Healthy;
        self.consecutive_failures = 0;
        self.stall_failures = 0;
        self.attempts = 0;
        self.reconnect_pending = false;
        self.pending_reason = None;
        self.cooldown_notice_sent = false;
    }

    /// Reset sesi (connect manual user / sesi berakhir). Cooldown
    /// dan sensitivitas dipertahankan: cooldown justru harus tetap
    /// berlaku sesudah auto-reconnect sukses, dan macet keras
    /// tetap bisa menembusnya.
    pub fn reset(&mut self) {
        self.reset_episode();
        self.physical_up = true;
    }

    /// User membatalkan (Putuskan manual, ganti profil, uninstall,
    /// toggle mati): watchdog berhenti mengejar reconnect.
    pub fn user_cancel(&mut self) {
        self.reset();
    }

    /// Sisa cooldown pada waktu monoton `now_secs`; 0 = bebas.
    fn cooldown_remaining(&self, now_secs: u64) -> u64 {
        let cooldown = self.params().cooldown_secs;
        match self.last_reconnect_at {
            Some(at) if cooldown > 0 => cooldown.saturating_sub(now_secs.saturating_sub(at)),
            _ => 0,
        }
    }

    /// Hasil satu health check trace beserta pengamatan trafik
    /// saat trace itu dijalankan. `now_secs` waktu monoton detik
    /// (acuan bebas, untuk cooldown).
    pub fn on_trace(&mut self, ok: bool, obs: TrafficObservation, now_secs: u64) -> WatchdogAction {
        match self.phase {
            WatchdogPhase::Reconnecting | WatchdogPhase::Backoff | WatchdogPhase::Exhausted => {
                return WatchdogAction::None;
            }
            WatchdogPhase::Healthy | WatchdogPhase::Suspect => {}
        }
        if ok {
            let recovered = self.phase == WatchdogPhase::Suspect || self.reconnect_pending;
            self.consecutive_failures = 0;
            self.stall_failures = 0;
            self.reconnect_pending = false;
            self.pending_reason = None;
            self.cooldown_notice_sent = false;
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
        let params = self.params();
        // Veto trafik sehat: rx mengalir di atas ambang berarti
        // tunnel hidup (mis. game berjalan); trace yang lambat
        // atau gagal di jaringan jitter bukan alasan memutus.
        if let (Some(veto_bps), Some(rx_bps)) = (params.veto_rx_bps, obs.rx_avg_bps) {
            if rx_bps > veto_bps {
                self.consecutive_failures = 0;
                self.stall_failures = 0;
                self.reconnect_pending = false;
                self.pending_reason = None;
                self.cooldown_notice_sent = false;
                self.phase = WatchdogPhase::Healthy;
                return WatchdogAction::Vetoed { rx_avg_bps: rx_bps };
            }
        }
        self.consecutive_failures += 1;
        if obs.stall_secs >= params.stall_window_secs {
            self.stall_failures += 1;
        } else {
            self.stall_failures = 0;
        }
        let threshold = obs.hard_stall
            || self.consecutive_failures >= params.failures_needed
            || self.stall_failures >= params.stall_trace_failures_needed;
        if !threshold {
            self.phase = WatchdogPhase::Suspect;
            return WatchdogAction::None;
        }
        let reason = ReconnectReason {
            failures: self.consecutive_failures,
            rx_avg_bps: obs.rx_avg_bps,
            stall_secs: obs.stall_secs,
            hard_stall: obs.hard_stall,
        };
        // Cooldown sesudah auto-reconnect sebelumnya: hanya macet
        // keras yang boleh menembusnya, sisanya menunggu. Counter
        // gagal dipertahankan agar sesudah cooldown habis satu
        // kegagalan berikutnya langsung memicu reconnect.
        let remaining = self.cooldown_remaining(now_secs);
        if remaining > 0 && !obs.hard_stall {
            self.phase = WatchdogPhase::Suspect;
            if self.cooldown_notice_sent {
                return WatchdogAction::None;
            }
            self.cooldown_notice_sent = true;
            return WatchdogAction::CooldownHeld {
                remaining_secs: remaining,
            };
        }
        self.reconnect_pending = true;
        self.pending_reason = Some(reason);
        self.begin_attempt(reason)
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
            let reason = self.pending_reason.unwrap_or(ReconnectReason {
                failures: self.consecutive_failures,
                rx_avg_bps: None,
                stall_secs: 0,
                hard_stall: false,
            });
            return self.begin_attempt(reason);
        }
        WatchdogAction::None
    }

    fn begin_attempt(&mut self, reason: ReconnectReason) -> WatchdogAction {
        if !self.physical_up {
            self.phase = WatchdogPhase::Suspect;
            return WatchdogAction::WaitForNetwork;
        }
        self.reconnect_pending = false;
        self.pending_reason = None;
        self.attempts += 1;
        self.phase = WatchdogPhase::Reconnecting;
        WatchdogAction::StartReconnect {
            attempt: self.attempts,
            reason,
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
            self.pending_reason = None;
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
            reason: ReconnectReason {
                failures: self.consecutive_failures,
                rx_avg_bps: None,
                stall_secs: 0,
                hard_stall: false,
            },
        }
    }

    /// Warp aktif lagi sesudah reconnect: counter percobaan reset
    /// dan cooldown dimulai dari `now_secs`.
    pub fn on_reconnect_succeeded(&mut self, now_secs: u64) -> WatchdogAction {
        let was_reconnecting = matches!(
            self.phase,
            WatchdogPhase::Reconnecting | WatchdogPhase::Backoff
        ) || self.attempts > 0;
        self.reset_episode();
        if was_reconnecting {
            self.last_reconnect_at = Some(now_secs);
            WatchdogAction::Recovered
        } else {
            WatchdogAction::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(rx_avg_bps: Option<u64>, stall_secs: u64) -> TrafficObservation {
        TrafficObservation {
            rx_avg_bps,
            stall_secs,
            hard_stall: false,
        }
    }

    fn low() -> TrafficObservation {
        obs(Some(120), 0)
    }

    fn hard() -> TrafficObservation {
        TrafficObservation {
            rx_avg_bps: Some(0),
            stall_secs: 15,
            hard_stall: true,
        }
    }

    fn start_attempt(action: WatchdogAction) -> u32 {
        match action {
            WatchdogAction::StartReconnect { attempt, .. } => attempt,
            other => panic!("bukan StartReconnect: {other:?}"),
        }
    }

    #[test]
    fn relaxed_is_default_and_fast_keeps_old_numbers() {
        assert_eq!(Sensitivity::default(), Sensitivity::Relaxed);
        let santai = Sensitivity::Relaxed.params();
        assert_eq!(santai.health_interval_secs, 10);
        assert_eq!(santai.trace_timeout_secs, 5);
        assert_eq!(santai.failures_needed, 3);
        assert_eq!(santai.stall_window_secs, 10);
        assert_eq!(santai.stall_trace_failures_needed, 2);
        assert_eq!(santai.veto_rx_bps, Some(32 * 1024));
        assert_eq!(santai.cooldown_secs, 300);
        let cepat = Sensitivity::Fast.params();
        assert_eq!(cepat.health_interval_secs, 5);
        assert_eq!(cepat.trace_timeout_secs, 3);
        assert_eq!(cepat.failures_needed, 2);
        assert_eq!(cepat.stall_window_secs, 5);
        assert_eq!(cepat.stall_trace_failures_needed, 1);
        assert_eq!(cepat.veto_rx_bps, None);
        assert_eq!(cepat.cooldown_secs, 0);
    }

    #[test]
    fn healthy_traffic_vetoes_trace_failures() {
        // Game mengalir (rx rata-rata di atas 32 KB/dtk): trace
        // gagal berkali-kali tidak boleh memutus koneksi.
        let mut w = Watchdog::new();
        let flowing = obs(Some(64 * 1024), 0);
        for i in 0..5 {
            assert_eq!(
                w.on_trace(false, flowing, 100 + i * 10),
                WatchdogAction::Vetoed {
                    rx_avg_bps: 64 * 1024
                }
            );
        }
        assert_eq!(w.phase(), WatchdogPhase::Healthy);
        assert_eq!(w.consecutive_failures(), 0);
        // Veto juga mereset kegagalan yang sudah terkumpul.
        w.on_trace(false, low(), 200);
        w.on_trace(false, low(), 210);
        assert_eq!(w.consecutive_failures(), 2);
        assert!(matches!(
            w.on_trace(false, flowing, 220),
            WatchdogAction::Vetoed { .. }
        ));
        assert_eq!(w.consecutive_failures(), 0);
        // Tepat di ambang bukan veto (harus di atas ambang).
        let at_threshold = obs(Some(32 * 1024), 0);
        assert_eq!(w.on_trace(false, at_threshold, 230), WatchdogAction::None);
        assert_eq!(w.consecutive_failures(), 1);
    }

    #[test]
    fn relaxed_three_failures_low_traffic_reconnects() {
        let mut w = Watchdog::new();
        assert_eq!(w.on_trace(false, low(), 0), WatchdogAction::None);
        assert_eq!(w.on_trace(false, low(), 10), WatchdogAction::None);
        assert_eq!(w.phase(), WatchdogPhase::Suspect);
        let action = w.on_trace(false, low(), 20);
        assert_eq!(start_attempt(action), 1);
        match action {
            WatchdogAction::StartReconnect { reason, .. } => {
                assert_eq!(reason.failures, 3);
                assert_eq!(reason.rx_avg_bps, Some(120));
                assert!(!reason.hard_stall);
                assert!(reason.describe_id().contains("trace gagal 3x"));
            }
            _ => unreachable!(),
        }
        assert_eq!(w.phase(), WatchdogPhase::Reconnecting);
    }

    #[test]
    fn relaxed_stall_needs_ten_seconds_and_two_trace_failures() {
        let mut w = Watchdog::new();
        // Stall 9 detik belum jalur cepat; kegagalan ini hanya
        // dihitung jalur berkala.
        assert_eq!(w.on_trace(false, obs(Some(10), 9), 0), WatchdogAction::None);
        // Stall 10 detik + trace gagal pertama: belum reconnect,
        // menunggu trace konfirmasi.
        assert_eq!(
            w.on_trace(false, obs(Some(10), 10), 3),
            WatchdogAction::None
        );
        // Trace konfirmasi gagal juga: reconnect.
        let action = w.on_trace(false, obs(Some(10), 13), 6);
        assert_eq!(start_attempt(action), 1);
        match action {
            WatchdogAction::StartReconnect { reason, .. } => {
                assert_eq!(reason.stall_secs, 13);
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn stall_failure_streak_breaks_without_stall() {
        let mut w = Watchdog::new();
        // Satu gagal saat stall, lalu gagal tanpa stall (trafik
        // sempat jalan): hitungan stall mulai dari nol lagi.
        // Total kegagalan berkala tetap di bawah 3 pada titik ini
        // hanya bila trace sehat menyela; di sini kegagalan ketiga
        // beruntun tetap memicu jalur berkala, jadi periksa lewat
        // trace sehat di tengah.
        assert_eq!(
            w.on_trace(false, obs(Some(10), 10), 0),
            WatchdogAction::None
        );
        assert_eq!(
            w.on_trace(true, obs(Some(10), 0), 3),
            WatchdogAction::Recovered
        );
        assert_eq!(
            w.on_trace(false, obs(Some(10), 11), 13),
            WatchdogAction::None
        );
        assert_eq!(w.phase(), WatchdogPhase::Suspect);
    }

    #[test]
    fn cooldown_holds_after_reconnect_until_five_minutes() {
        let mut w = Watchdog::new();
        for t in [0, 10, 20] {
            w.on_trace(false, low(), t);
        }
        assert_eq!(w.phase(), WatchdogPhase::Reconnecting);
        assert_eq!(w.on_reconnect_succeeded(30), WatchdogAction::Recovered);
        // Macet lagi 1 menit sesudahnya: ambang tercapai tetapi
        // cooldown menahan, dilaporkan sekali saja.
        assert_eq!(w.on_trace(false, low(), 90), WatchdogAction::None);
        assert_eq!(w.on_trace(false, low(), 100), WatchdogAction::None);
        assert_eq!(
            w.on_trace(false, low(), 110),
            WatchdogAction::CooldownHeld {
                remaining_secs: 220
            }
        );
        assert_eq!(w.phase(), WatchdogPhase::Suspect);
        // Kegagalan berikutnya dalam cooldown: tidak spam laporan.
        assert_eq!(w.on_trace(false, low(), 120), WatchdogAction::None);
        // Sesudah 5 menit dari reconnect sukses (t=30): bebas.
        assert_eq!(start_attempt(w.on_trace(false, low(), 331)), 1);
    }

    #[test]
    fn hard_stall_breaks_cooldown() {
        let mut w = Watchdog::new();
        for t in [0, 10, 20] {
            w.on_trace(false, low(), t);
        }
        w.on_reconnect_succeeded(30);
        // rx nol total 15 detik + tx jalan + trace gagal di tengah
        // cooldown: langsung reconnect.
        let action = w.on_trace(false, hard(), 90);
        assert_eq!(start_attempt(action), 1);
        match action {
            WatchdogAction::StartReconnect { reason, .. } => {
                assert!(reason.hard_stall);
                assert!(reason.describe_id().contains("macet keras"));
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn fast_mode_reproduces_old_behavior() {
        let mut w = Watchdog::with_sensitivity(Sensitivity::Fast);
        // Tanpa veto: trafik mengalir pun 2 gagal = reconnect.
        let flowing = obs(Some(1024 * 1024), 0);
        assert_eq!(w.on_trace(false, flowing, 0), WatchdogAction::None);
        assert_eq!(start_attempt(w.on_trace(false, flowing, 5)), 1);
        w.on_reconnect_succeeded(10);
        // Tanpa cooldown: stall 5 detik + 1 gagal langsung lagi.
        assert_eq!(start_attempt(w.on_trace(false, obs(Some(0), 5), 15)), 1);
    }

    #[test]
    fn success_resets_failure_counter() {
        let mut w = Watchdog::new();
        w.on_trace(false, low(), 0);
        w.on_trace(false, low(), 10);
        assert_eq!(w.on_trace(true, low(), 20), WatchdogAction::Recovered);
        assert_eq!(w.phase(), WatchdogPhase::Healthy);
        assert_eq!(w.consecutive_failures(), 0);
        assert_eq!(w.on_trace(false, low(), 30), WatchdogAction::None);
    }

    #[test]
    fn traffic_observation_helpers() {
        let sample = |rx: u64, tx: u64, at_ms: u64| TrafficSample {
            rx_bytes: rx,
            tx_bytes: tx,
            at_ms,
        };
        // rx 640 KB dalam 10 detik = 64 KB/dtk.
        let samples: Vec<_> = (0..=10)
            .map(|i| sample(i * 64 * 1024, i * 1024, i * 1000))
            .collect();
        assert_eq!(rx_avg_bps(&samples, 10), Some(64 * 1024));
        // Riwayat belum 10 detik: tidak menebak.
        assert_eq!(rx_avg_bps(&samples[..5], 10), None);
        assert_eq!(rx_avg_bps(&[], 10), None);
        // Stall: tx jalan, rx nyaris nol selama 12 detik.
        let stalled: Vec<_> = (0..=12).map(|i| sample(500, i * 4000, i * 1000)).collect();
        assert_eq!(stall_duration_secs(&stalled), 12);
        assert!(!is_hard_stall(&stalled));
        // Macet keras: rx persis nol 15 detik, tx bertambah.
        let hard_samples: Vec<_> = (0..=15).map(|i| sample(0, i * 4000, i * 1000)).collect();
        assert!(is_hard_stall(&hard_samples));
        assert_eq!(stall_duration_secs(&hard_samples), 15);
        // Idle (tidak ada tx) bukan stall.
        let idle: Vec<_> = (0..=12).map(|i| sample(0, 0, i * 1000)).collect();
        assert_eq!(stall_duration_secs(&idle), 0);
        assert!(!is_hard_stall(&idle));
        // rx sehat bukan stall.
        assert_eq!(stall_duration_secs(&samples), 0);
    }

    #[test]
    fn stall_detection_window() {
        assert!(is_traffic_stall(200, 50_000));
        assert!(is_traffic_stall(0, 1));
        assert!(!is_traffic_stall(50_000, 50_000));
        assert!(!is_traffic_stall(0, 0));
        assert!(!is_traffic_stall(1024, 50_000));
    }

    #[test]
    fn physical_network_down_does_not_consume_attempts() {
        let mut w = Watchdog::new();
        assert_eq!(w.on_physical_network(false), WatchdogAction::WaitForNetwork);
        for i in 0..5 {
            assert_eq!(
                w.on_trace(false, hard(), i * 10),
                WatchdogAction::WaitForNetwork
            );
        }
        assert_eq!(w.consecutive_failures(), 0);
        assert_eq!(w.attempts(), 0);
        assert_eq!(w.on_physical_network(true), WatchdogAction::None);
        assert_eq!(w.on_trace(false, low(), 100), WatchdogAction::None);
        assert_eq!(w.consecutive_failures(), 1);
    }

    #[test]
    fn backoff_sequence_and_exhaustion_after_five() {
        let mut w = Watchdog::new();
        for t in [0, 10, 20] {
            w.on_trace(false, low(), t);
        }
        assert_eq!(w.phase(), WatchdogPhase::Reconnecting);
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
            assert_eq!(start_attempt(w.on_backoff_elapsed()), i as u32 + 2);
        }
        assert_eq!(w.on_reconnect_failed(), WatchdogAction::Exhausted);
        assert_eq!(w.phase(), WatchdogPhase::Exhausted);
        assert_eq!(w.on_backoff_elapsed(), WatchdogAction::None);
        assert_eq!(w.on_trace(false, low(), 999), WatchdogAction::None);
    }

    #[test]
    fn backoff_held_while_physical_network_down() {
        let mut w = Watchdog::new();
        w.on_trace(false, hard(), 0);
        assert_eq!(w.phase(), WatchdogPhase::Reconnecting);
        assert!(matches!(
            w.on_reconnect_failed(),
            WatchdogAction::ScheduleBackoff { .. }
        ));
        w.on_physical_network(false);
        assert_eq!(w.on_backoff_elapsed(), WatchdogAction::WaitForNetwork);
        assert_eq!(w.attempts(), 1);
        assert_eq!(w.phase(), WatchdogPhase::Backoff);
        w.on_physical_network(true);
        assert_eq!(start_attempt(w.on_backoff_elapsed()), 2);
    }

    #[test]
    fn user_cancel_resets_episode_but_keeps_cooldown() {
        let mut w = Watchdog::new();
        for t in [0, 10, 20] {
            w.on_trace(false, low(), t);
        }
        w.on_reconnect_succeeded(30);
        w.on_trace(false, low(), 40);
        w.user_cancel();
        assert_eq!(w.phase(), WatchdogPhase::Healthy);
        assert_eq!(w.attempts(), 0);
        assert_eq!(w.consecutive_failures(), 0);
        assert_eq!(w.on_backoff_elapsed(), WatchdogAction::None);
        // Cooldown tetap berlaku sesudah cancel/reset sesi.
        w.on_trace(false, low(), 50);
        w.on_trace(false, low(), 60);
        assert!(matches!(
            w.on_trace(false, low(), 70),
            WatchdogAction::CooldownHeld { .. }
        ));
    }

    #[test]
    fn sensitivity_switch_resets_episode() {
        let mut w = Watchdog::new();
        w.on_trace(false, low(), 0);
        w.on_trace(false, low(), 10);
        w.set_sensitivity(Sensitivity::Fast);
        assert_eq!(w.consecutive_failures(), 0);
        assert_eq!(w.sensitivity(), Sensitivity::Fast);
        // Ambang Cepat berlaku seketika.
        assert_eq!(start_attempt(w.on_trace(false, obs(Some(0), 5), 20)), 1);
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
