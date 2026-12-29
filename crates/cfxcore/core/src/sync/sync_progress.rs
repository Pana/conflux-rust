// Copyright 2019 Conflux Foundation. All rights reserved.
// Conflux is free software and distributed under GNU General Public License.
// See http://www.gnu.org/licenses/

use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

/// Minimum smoothed rate (items/s * 1000) before zero-progress decay clears
/// stale rate/ETA values.
const MIN_RATE_MILLI: u64 = 50;

/// Snapshot of a `SyncProgress` tracker.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProgressSnapshot {
    pub start: u64,
    pub current: u64,
    pub total: u64,
    pub rate: f64,
    pub eta_secs: Option<u64>,
}

impl ProgressSnapshot {
    /// Returns phase completion percentage (0.0..=100.0) relative to
    /// `[start, total]`, or `None` if `total` is unknown (`0`).
    pub fn phase_pct(&self) -> Option<f64> {
        if self.total == 0 {
            return None;
        }
        if self.total > self.start {
            let span = (self.total - self.start) as f64;
            let done = self.current.saturating_sub(self.start) as f64;
            Some((100.0 * done / span).clamp(0.0, 100.0))
        } else {
            Some(100.0)
        }
    }
}

/// Lock-free progress tracker for sync phases with smoothed rate and ETA
/// estimation.
pub struct SyncProgress {
    start: AtomicU64,
    current: AtomicU64,
    total: AtomicU64,
    phase_start_nanos: AtomicU64,
    last_sample_count: AtomicU64,
    last_sample_nanos: AtomicU64,
    /// Smoothed processing rate in milli-items per second (`items/s * 1000`).
    rate_milli: AtomicU64,
}

impl Default for SyncProgress {
    fn default() -> Self { Self::new() }
}

impl SyncProgress {
    pub fn new() -> Self {
        SyncProgress {
            start: AtomicU64::new(0),
            current: AtomicU64::new(0),
            total: AtomicU64::new(0),
            phase_start_nanos: AtomicU64::new(0),
            last_sample_count: AtomicU64::new(0),
            last_sample_nanos: AtomicU64::new(0),
            rate_milli: AtomicU64::new(0),
        }
    }

    /// Reset progress tracking for a new phase using `start` as the baseline.
    ///
    /// Setting `last_sample_count = start` prevents a false rate spike when
    /// resuming from a high epoch height (e.g., 143,800,000).
    pub fn reset(&self, start: u64, total: u64) {
        let now_nanos = Self::now_nanos();
        self.start.store(start, Ordering::Relaxed);
        self.current.store(start, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
        self.phase_start_nanos.store(now_nanos, Ordering::Relaxed);
        self.last_sample_count.store(start, Ordering::Relaxed);
        self.last_sample_nanos.store(now_nanos, Ordering::Relaxed);
        self.rate_milli.store(0, Ordering::Relaxed);
    }

    pub fn set_current(&self, current: u64) {
        self.current.store(current, Ordering::Relaxed);
    }

    pub fn set_total(&self, total: u64) {
        self.total.store(total, Ordering::Relaxed);
    }

    pub fn total(&self) -> u64 { self.total.load(Ordering::Relaxed) }

    fn now_nanos() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64
    }

    /// Update the smoothed rate estimation. Intended to be called periodically
    /// (e.g., every 5s from the status log timer).
    pub fn update_rate(&self) {
        let now = Self::now_nanos();
        self.update_rate_at(now);
    }

    fn update_rate_at(&self, now_nanos: u64) {
        let current = self.current.load(Ordering::Relaxed);
        let last_count = self.last_sample_count.load(Ordering::Relaxed);
        let last_nanos = self.last_sample_nanos.load(Ordering::Relaxed);

        if now_nanos <= last_nanos {
            return;
        }
        let elapsed_secs = (now_nanos - last_nanos) as f64 / 1_000_000_000.0;
        if elapsed_secs < 1.0 {
            return;
        }

        let delta = current.saturating_sub(last_count);
        let new_rate = delta as f64 / elapsed_secs;

        let old_rate_milli = self.rate_milli.load(Ordering::Relaxed);
        let mut smoothed_milli = if old_rate_milli == 0 {
            (new_rate * 1000.0).round() as u64
        } else {
            let old_rate = old_rate_milli as f64 / 1000.0;
            ((0.3 * new_rate + 0.7 * old_rate) * 1000.0).round() as u64
        };

        if delta == 0 && smoothed_milli < MIN_RATE_MILLI {
            smoothed_milli = 0;
        }

        self.rate_milli.store(smoothed_milli, Ordering::Relaxed);
        self.last_sample_count.store(current, Ordering::Relaxed);
        self.last_sample_nanos.store(now_nanos, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> ProgressSnapshot {
        let start = self.start.load(Ordering::Relaxed);
        let current = self.current.load(Ordering::Relaxed);
        let total = self.total.load(Ordering::Relaxed);
        let rate_milli = self.rate_milli.load(Ordering::Relaxed);
        let rate = rate_milli as f64 / 1000.0;

        let eta_secs = if total > 0 && rate > 0.0 && current < total {
            Some(((total - current) as f64 / rate) as u64)
        } else {
            None
        };

        ProgressSnapshot {
            start,
            current,
            total,
            rate,
            eta_secs,
        }
    }
}

/// Format seconds into a compact human-readable duration string.
pub fn format_duration(secs: u64) -> String {
    if secs < 60 {
        format!("{}s", secs)
    } else if secs < 3600 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else if secs < 86400 {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    } else {
        format!("{}d {}h", secs / 86400, (secs % 86400) / 3600)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_duration_covers_all_units() {
        assert_eq!(format_duration(0), "0s");
        assert_eq!(format_duration(59), "59s");
        assert_eq!(format_duration(60), "1m 0s");
        assert_eq!(format_duration(125), "2m 5s");
        assert_eq!(format_duration(3599), "59m 59s");
        assert_eq!(format_duration(3600), "1h 0m");
        assert_eq!(format_duration(3661), "1h 1m");
        assert_eq!(format_duration(86399), "23h 59m");
        assert_eq!(format_duration(86400), "1d 0h");
        assert_eq!(format_duration(90061), "1d 1h");
    }

    #[test]
    fn high_epoch_baseline_avoids_rate_spike_and_computes_phase_pct() {
        let progress = SyncProgress::new();
        let start = 143_800_000;
        let total = 144_800_000;
        progress.reset(start, total);
        let t0 = progress.last_sample_nanos.load(Ordering::Relaxed);

        // No progress after 5s should yield 0 rate and no ETA.
        progress.update_rate_at(t0 + 5_000_000_000);
        let snap = progress.snapshot();
        assert_eq!(snap.rate, 0.0);
        assert_eq!(snap.eta_secs, None);
        assert_eq!(snap.phase_pct(), Some(0.0));

        // Advance 500 epochs over 5s => 100 epochs/s, 0.05% of phase.
        progress.set_current(start + 500);
        progress.update_rate_at(t0 + 10_000_000_000);
        let snap = progress.snapshot();
        assert!((snap.rate - 100.0).abs() < 1e-6);
        assert_eq!(snap.eta_secs, Some(9995));
        assert!((snap.phase_pct().unwrap() - 0.05).abs() < 1e-6);

        // Reaching or exceeding total clamps pct to 100% and clears ETA.
        progress.set_current(total + 10);
        let snap = progress.snapshot();
        assert_eq!(snap.phase_pct(), Some(100.0));
        assert_eq!(snap.eta_secs, None);
    }

    #[test]
    fn zero_progress_decay_clears_stale_rate_and_eta() {
        let progress = SyncProgress::new();
        progress.reset(0, 1000);
        let t0 = progress.last_sample_nanos.load(Ordering::Relaxed);

        // Establish a small non-zero rate: 100 milli-items/s (0.1/s).
        progress.set_current(1);
        progress.update_rate_at(t0 + 10_000_000_000);
        let snap = progress.snapshot();
        assert!((snap.rate - 0.1).abs() < 1e-6);
        assert!(snap.eta_secs.is_some());

        // After 1 zero-progress sample: 0.7 * 100 = 70 milli (>= 50), kept.
        progress.update_rate_at(t0 + 15_000_000_000);
        assert!((progress.snapshot().rate - 0.07).abs() < 1e-6);

        // After 2nd zero-progress sample: 0.7 * 70 = 49 milli (< 50), cleared.
        progress.update_rate_at(t0 + 20_000_000_000);
        let snap = progress.snapshot();
        assert_eq!(snap.rate, 0.0);
        assert_eq!(snap.eta_secs, None);
    }
}
