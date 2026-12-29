//! 确定性纯 Rust PRNG（SplitMix64），由构造种子驱动，供 `random_delay_ms` 使用。

#[derive(Debug, Clone)]
pub(crate) struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub(crate) fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// 闭区间 `[min, max]` 均匀整数；区间跨度 ≤ 600_001，取模偏差可忽略且完全可重复。
    pub(crate) fn range_inclusive(&mut self, min: u32, max: u32) -> u32 {
        if min >= max {
            return min;
        }
        let span = u64::from(max) - u64::from(min) + 1;
        let offset = (self.next_u64() % span) as u32;
        min.saturating_add(offset)
    }
}
