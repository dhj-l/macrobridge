//! 基于 `QueryPerformanceCounter` 的单调微秒时钟（PRD 11.4 / 契约 7.5）。

use std::sync::atomic::{AtomicU64, Ordering};

use core_types::Clock;

use crate::win32;

const DEFAULT_FALLBACK_FREQ_HZ: u64 = 10_000_000;

/// Windows 高精度性能计数器时钟。启动时缓存频率，`now_micros` 只读单调 QPC，不受系统墙上时钟调整影响。
#[derive(Debug)]
pub struct QpcClock {
    frequency_hz: u64,
    last_micros: AtomicU64,
}

impl QpcClock {
    /// 创建时钟并缓存一次 `QueryPerformanceFrequency` 结果（查询失败时回退 10MHz 基准）。
    pub fn new() -> Self {
        let frequency_hz = win32::clock::query_frequency_hz()
            .map(|f| f as u64)
            .unwrap_or(DEFAULT_FALLBACK_FREQ_HZ)
            .max(1);
        Self {
            frequency_hz,
            last_micros: AtomicU64::new(0),
        }
    }

    /// 返回缓存的计数器频率（Hz）。
    pub fn frequency_hz(&self) -> u64 {
        self.frequency_hz
    }
}

impl Default for QpcClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for QpcClock {
    fn now_micros(&self) -> u64 {
        let ticks = win32::clock::query_counter().unwrap_or(0).max(0) as u128;
        // 使用 u128 中间计算避免 ticks * 1_000_000 乘法溢出。
        let us_u128 = ticks
            .saturating_mul(1_000_000_u128)
            .checked_div(u128::from(self.frequency_hz))
            .unwrap_or(0);
        let us = u64::try_from(us_u128).unwrap_or(u64::MAX);
        // fetch_max 保证多线程并发读取时也单调不减。
        let prev = self.last_micros.fetch_max(us, Ordering::Relaxed);
        us.max(prev)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qpc_clock_is_monotonic_non_decreasing_across_threads() {
        let clock = QpcClock::new();
        assert!(clock.frequency_hz() > 0);
        let first = clock.now_micros();
        let mut prev = first;
        for _ in 0..256 {
            let next = clock.now_micros();
            assert!(next >= prev);
            prev = next;
        }

        let shared = std::sync::Arc::new(clock);
        let mut handles = Vec::new();
        for _ in 0..4 {
            let c = std::sync::Arc::clone(&shared);
            handles.push(std::thread::spawn(move || {
                let mut prev = 0_u64;
                let mut seen = 0_u64;
                for _ in 0..2_000 {
                    let v = c.now_micros();
                    assert!(v >= prev);
                    prev = v;
                    seen = seen.max(v);
                }
                seen
            }));
        }
        let mut max_seen = 0_u64;
        for h in handles {
            max_seen = max_seen.max(h.join().unwrap());
        }
        assert!(shared.now_micros() >= max_seen);
    }

    #[test]
    fn qpc_clock_default_matches_new() {
        let clock = QpcClock::default();
        let v = core_types::Clock::now_micros(&clock);
        assert!(v > 0);
        assert!(clock.frequency_hz() >= 1_000);
    }
}
