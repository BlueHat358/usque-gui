//! Indikator trafik (F23): laju unduh/unggah dari counter byte
//! interface TUN (`/sys/class/net/usque0/statistics/{rx,tx}_bytes`).
//! Logika murni: sampel counter + waktu → laju + total sesi.
//! Pembacaan file sysfs dilakukan pemanggil (GUI).

/// Satu sampel counter interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrafficSample {
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    /// Waktu sampel dalam milidetik monoton (sejak titik acuan bebas).
    pub at_ms: u64,
}

/// Hasil hitung laju antara dua sampel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrafficRate {
    pub down_bps: f64,
    pub up_bps: f64,
}

/// Hitung laju byte/detik antara dua sampel. Counter yang mundur
/// (interface dibuat ulang) menghasilkan laju 0, bukan negatif;
/// selang waktu nol juga 0.
pub fn rate_between(prev: &TrafficSample, now: &TrafficSample) -> TrafficRate {
    let dt_ms = now.at_ms.saturating_sub(prev.at_ms);
    if dt_ms == 0 {
        return TrafficRate {
            down_bps: 0.0,
            up_bps: 0.0,
        };
    }
    let dt = dt_ms as f64 / 1000.0;
    TrafficRate {
        down_bps: now.rx_bytes.saturating_sub(prev.rx_bytes) as f64 / dt,
        up_bps: now.tx_bytes.saturating_sub(prev.tx_bytes) as f64 / dt,
    }
}

/// Total sesi: selisih counter sekarang terhadap counter awal sesi.
/// Counter mundur → total dihitung dari awal baru (tidak negatif).
pub fn session_total(start: &TrafficSample, now: &TrafficSample) -> (u64, u64) {
    (
        now.rx_bytes.saturating_sub(start.rx_bytes),
        now.tx_bytes.saturating_sub(start.tx_bytes),
    )
}

/// Format laju manusiawi: B/s, KB/s, MB/s, GB/s (basis 1024).
pub fn format_rate(bps: f64) -> String {
    const UNITS: [&str; 4] = ["B/s", "KB/s", "MB/s", "GB/s"];
    let mut value = bps.max(0.0);
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Format total byte manusiawi: B, KB, MB, GB (basis 1024).
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Riwayat laju untuk sparkline: ring buffer terbatas.
#[derive(Debug, Clone)]
pub struct RateHistory {
    capacity: usize,
    down: Vec<f64>,
    up: Vec<f64>,
}

impl RateHistory {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            down: Vec::new(),
            up: Vec::new(),
        }
    }

    pub fn push(&mut self, rate: TrafficRate) {
        self.down.push(rate.down_bps);
        self.up.push(rate.up_bps);
        if self.down.len() > self.capacity {
            let excess = self.down.len() - self.capacity;
            self.down.drain(..excess);
            self.up.drain(..excess);
        }
    }

    pub fn down(&self) -> &[f64] {
        &self.down
    }

    pub fn up(&self) -> &[f64] {
        &self.up
    }

    /// Nilai maksimum kedua arah (untuk skala sparkline); minimal 1
    /// agar pembagian skala tidak nol.
    pub fn max_bps(&self) -> f64 {
        self.down
            .iter()
            .chain(self.up.iter())
            .copied()
            .fold(1.0_f64, f64::max)
    }

    pub fn clear(&mut self) {
        self.down.clear();
        self.up.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(rx: u64, tx: u64, at_ms: u64) -> TrafficSample {
        TrafficSample {
            rx_bytes: rx,
            tx_bytes: tx,
            at_ms,
        }
    }

    #[test]
    fn rate_from_delta() {
        let r = rate_between(&sample(1000, 500, 0), &sample(3000, 1500, 1000));
        assert_eq!(r.down_bps, 2000.0);
        assert_eq!(r.up_bps, 1000.0);
    }

    #[test]
    fn rate_half_second_interval() {
        let r = rate_between(&sample(0, 0, 0), &sample(1024, 512, 500));
        assert_eq!(r.down_bps, 2048.0);
        assert_eq!(r.up_bps, 1024.0);
    }

    #[test]
    fn counter_reset_and_zero_interval_are_zero_not_negative() {
        let r = rate_between(&sample(5000, 5000, 1000), &sample(10, 10, 2000));
        assert_eq!(r.down_bps, 0.0);
        assert_eq!(r.up_bps, 0.0);
        let r = rate_between(&sample(0, 0, 1000), &sample(9999, 9999, 1000));
        assert_eq!(r.down_bps, 0.0);
    }

    #[test]
    fn session_total_saturates() {
        assert_eq!(
            session_total(&sample(100, 50, 0), &sample(1100, 550, 5)),
            (1000, 500)
        );
        assert_eq!(
            session_total(&sample(100, 50, 0), &sample(10, 5, 5)),
            (0, 0)
        );
    }

    #[test]
    fn formats() {
        assert_eq!(format_rate(0.0), "0 B/s");
        assert_eq!(format_rate(512.0), "512 B/s");
        assert_eq!(format_rate(2048.0), "2.0 KB/s");
        assert_eq!(format_rate(5.0 * 1024.0 * 1024.0), "5.0 MB/s");
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(3 * 1024 * 1024), "3.0 MB");
    }

    #[test]
    fn history_is_bounded_and_scales() {
        let mut h = RateHistory::new(3);
        for i in 0..5 {
            h.push(TrafficRate {
                down_bps: i as f64 * 100.0,
                up_bps: 0.0,
            });
        }
        assert_eq!(h.down(), &[200.0, 300.0, 400.0]);
        assert_eq!(h.max_bps(), 400.0);
        h.clear();
        assert!(h.down().is_empty());
        assert_eq!(h.max_bps(), 1.0);
    }
}
