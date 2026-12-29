//! 高精度可等待定时器与跨线程唤醒 Event（PRD 11.4 / 契约 7.5，引擎空闲零忙轮询）。

use std::time::Duration;

use core_types::ApiError;
use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::INFINITE;

use crate::win32;

/// 将可选微秒超时换算为 `WaitForSingleObject` 使用的毫秒值（`None` → `INFINITE`，非零微秒向上取整且不把 0xFFFFFFFF 当超时）。
pub fn timeout_micros_to_wait_ms(timeout_micros: Option<u64>) -> u32 {
    match timeout_micros {
        None => INFINITE,
        Some(0) => 0,
        Some(us) => {
            let ms = us.saturating_add(999) / 1000;
            let max_finite = u64::from(INFINITE - 1);
            u32::try_from(ms.min(max_finite)).unwrap_or(INFINITE - 1)
        }
    }
}

/// 计算 `SetWaitableTimer` 所需的相对到期时间（负数 100 纳秒单位）。
pub fn relative_due_time_hns(timeout_micros: u64) -> i64 {
    let hns = timeout_micros.saturating_mul(10).min(i64::MAX as u64);
    -(hns as i64)
}

/// 高精度可等待定时器（优先 Windows 10 1803+ `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`，老系统回退普通手动重置定时器）。
///
/// 句柄以整数地址值保存（非指针引用），因此本结构体自动实现 `Send + Sync`，可通过 `Arc<HighResWaitTimer>` 在其他线程调用 `wake()`。
/// 不使用 `timeBeginPeriod`，因此无需修改系统全局定时器分辨率。
#[derive(Debug)]
pub struct HighResWaitTimer {
    timer_handle: usize,
    wake_event: usize,
    high_resolution: bool,
}

impl HighResWaitTimer {
    /// 创建高精度定时器与自动重置唤醒事件；若高精度创建失败则回退普通定时器，事件失败时保留纯休眠兜底。
    pub fn new() -> Self {
        let (timer_handle, high_resolution) = match win32::timer::create_timer(true) {
            Some(h) => (h, true),
            None => (win32::timer::create_timer(false).unwrap_or(0), false),
        };
        let wake_event = win32::timer::create_wake_event().unwrap_or(0);
        Self {
            timer_handle,
            wake_event,
            high_resolution: high_resolution && timer_handle != 0,
        }
    }

    /// 是否成功启用了 Windows 高精度定时器（`false` 表示使用普通定时器或纯 Event 回退路径）。
    pub fn is_high_resolution(&self) -> bool {
        self.high_resolution
    }

    /// 等待最长 `timeout_micros` 微秒（超时到期或收到 `wake()` 信号均返回 `Ok(())`）。
    ///
    /// - `None`：仅无限挂起等待 `wake()`（不会使用手动重置定时器，因此不会受上次超时残留信号影响）。
    /// - `Some(0)`：立即返回 `Ok(())`。
    pub fn wait_until(&self, timeout_micros: Option<u64>) -> Result<(), ApiError> {
        match timeout_micros {
            None => self.wait_infinite_until_wake(),
            Some(0) => Ok(()),
            Some(us) => {
                if self.timer_handle != 0 {
                    let due = relative_due_time_hns(us);
                    if win32::timer::arm_timer_relative(self.timer_handle, due).is_ok() {
                        let code = if self.wake_event != 0 {
                            win32::timer::wait_multiple_2(
                                self.timer_handle,
                                self.wake_event,
                                INFINITE,
                            )
                        } else {
                            win32::timer::wait_single(
                                self.timer_handle,
                                timeout_micros_to_wait_ms(Some(us)),
                            )
                        };
                        if code == WAIT_OBJECT_0.0
                            || code == WAIT_OBJECT_0.0 + 1
                            || code == WAIT_TIMEOUT.0
                        {
                            return Ok(());
                        }
                        return Err(ApiError::new(
                            "TIMER_WAIT_FAILED",
                            format!("等待高精度定时器失败（系统返回码 0x{code:08X}）"),
                        ));
                    }
                }

                // 回退路径：无定时器（或 SetWaitableTimer 失败）时仅等待唤醒 Event，外部 wake() 同样可立即唤醒。
                if self.wake_event != 0 {
                    let ms = timeout_micros_to_wait_ms(Some(us));
                    let code = win32::timer::wait_single(self.wake_event, ms);
                    if code == WAIT_OBJECT_0.0 || code == WAIT_TIMEOUT.0 {
                        return Ok(());
                    }
                    return Err(ApiError::new(
                        "TIMER_WAIT_FAILED",
                        format!("等待唤醒事件失败（系统返回码 0x{code:08X}）"),
                    ));
                }

                std::thread::park_timeout(Duration::from_micros(us.min(60_000_000)));
                Ok(())
            }
        }
    }

    fn wait_infinite_until_wake(&self) -> Result<(), ApiError> {
        if self.wake_event != 0 {
            let code = win32::timer::wait_single(self.wake_event, INFINITE);
            if code == WAIT_OBJECT_0.0 {
                return Ok(());
            }
            return Err(ApiError::new(
                "TIMER_WAIT_FAILED",
                format!("无限等待唤醒事件失败（系统返回码 0x{code:08X}）"),
            ));
        }
        // 极端句柄创建失败兜底：有限长休眠而非永久 park，绝不忙轮询。
        std::thread::park_timeout(Duration::from_secs(1));
        Ok(())
    }

    /// 从任意线程唤醒正在 `wait_until` 中挂起的等待者。
    pub fn wake(&self) {
        if self.wake_event != 0 {
            let _ = win32::timer::set_event_signal(self.wake_event);
        }
    }
}

impl Default for HighResWaitTimer {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for HighResWaitTimer {
    fn drop(&mut self) {
        if self.timer_handle != 0 {
            win32::sysinfo::close_kernel_handle(self.timer_handle);
            self.timer_handle = 0;
        }
        if self.wake_event != 0 {
            win32::sysinfo::close_kernel_handle(self.wake_event);
            self.wake_event = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Instant;

    #[test]
    fn timeout_ms_conversion_handles_none_zero_and_rounding() {
        assert_eq!(timeout_micros_to_wait_ms(None), INFINITE);
        assert_eq!(timeout_micros_to_wait_ms(Some(0)), 0);
        assert_eq!(timeout_micros_to_wait_ms(Some(1)), 1);
        assert_eq!(timeout_micros_to_wait_ms(Some(1_000)), 1);
        assert_eq!(timeout_micros_to_wait_ms(Some(1_001)), 2);
        assert_eq!(timeout_micros_to_wait_ms(Some(10_000)), 10);
        assert_eq!(timeout_micros_to_wait_ms(Some(u64::MAX)), INFINITE - 1);
    }

    #[test]
    fn relative_due_time_is_negative_and_saturates() {
        assert_eq!(relative_due_time_hns(10_000), -100_000);
        assert_eq!(relative_due_time_hns(1), -10);
        assert!(relative_due_time_hns(u64::MAX) < 0);
    }

    #[test]
    fn short_timeout_waits_at_least_five_ms() {
        let timer = HighResWaitTimer::new();
        let start = Instant::now();
        timer.wait_until(Some(10_000)).unwrap();
        let elapsed = start.elapsed();
        assert!(
            elapsed >= Duration::from_millis(5),
            "10ms 定时器超时过早返回：{elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "10ms 定时器超时严重超时：{elapsed:?}"
        );
    }

    #[test]
    fn pre_signaled_wake_returns_quickly() {
        let timer = HighResWaitTimer::default();
        timer.wake();
        let start = Instant::now();
        timer.wait_until(Some(500_000)).unwrap();
        assert!(
            start.elapsed() < Duration::from_millis(100),
            "预先 wake 后应立即返回，实际 {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn cross_thread_wake_interrupts_infinite_wait() {
        let timer = Arc::new(HighResWaitTimer::new());
        let waker_timer = Arc::clone(&timer);
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(15));
            waker_timer.wake();
        });
        let start = Instant::now();
        timer.wait_until(None).unwrap();
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "跨线程 wake 未能及时唤醒无限等待：{:?}",
            start.elapsed()
        );
        handle.join().unwrap();
    }

    #[test]
    fn zero_timeout_returns_immediately_and_manual_timer_reusable() {
        let timer = HighResWaitTimer::new();
        let start = Instant::now();
        timer.wait_until(Some(0)).unwrap();
        assert!(start.elapsed() < Duration::from_millis(50));
        // 连续两次超时（中间无 wake）验证手动重置定时器每次重新设置后不会残留上次信号造成立即返回。
        let start_second = Instant::now();
        timer.wait_until(Some(5_000)).unwrap();
        assert!(start_second.elapsed() >= Duration::from_millis(1));
    }
}
