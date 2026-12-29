//! 真实测试会话（`test_macro_live`）状态与可取消倒计时截止时间管理。
//!
//! 倒计时由引擎宿主线程的 `HighResWaitTimer` 驱动（零忙轮询）：取消会话或急停时仅修改状态并
//! 调用 `timer.wake()` 立即打断 `wait_until`，无需独立 condvar 线程也不会产生跨线程状态竞态。

use std::sync::{Arc, Mutex};

use core_types::{CompiledProgram, RunOutcome, TestSessionDto, TestSessionStatus};

use crate::state::lock_or_recover;

pub struct LiveTestRecord {
    pub session_id: String,
    pub macro_id: String,
    pub macro_name: String,
    pub countdown_ms: u32,
    pub status: TestSessionStatus,
    pub message: Option<String>,
    pub due_micros: u64,
    pub program: Arc<CompiledProgram>,
}

#[derive(Default)]
pub struct LiveTestInner {
    pub current: Option<LiveTestRecord>,
    pub shutdown: bool,
}

pub struct LiveTestShared {
    pub inner: Mutex<LiveTestInner>,
    revision: std::sync::atomic::AtomicU64,
}

impl LiveTestShared {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(LiveTestInner::default()),
            revision: std::sync::atomic::AtomicU64::new(1),
        }
    }

    pub fn bump_revision(&self) -> u64 {
        self.revision
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            .wrapping_add(1)
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn dto(&self) -> Option<TestSessionDto> {
        let inner = lock_or_recover(&self.inner);
        inner.current.as_ref().map(|r| TestSessionDto {
            session_id: r.session_id.clone(),
            macro_id: r.macro_id.clone(),
            countdown_ms: r.countdown_ms,
            status: r.status,
            message: r.message.clone(),
        })
    }

    pub fn next_deadline_micros(&self, now_micros: u64) -> Option<u64> {
        let inner = lock_or_recover(&self.inner);
        inner.current.as_ref().and_then(|r| {
            if r.status == TestSessionStatus::CountingDown {
                Some(r.due_micros.saturating_sub(now_micros))
            } else {
                None
            }
        })
    }

    /// 取消处于倒计时或执行中的会话；返回被取消会话的 `session_id`（供发送 `StopTask`）。
    pub fn cancel_active(&self, reason: &str) -> Option<String> {
        let mut inner = lock_or_recover(&self.inner);
        let rec = inner.current.as_mut()?;
        if matches!(
            rec.status,
            TestSessionStatus::CountingDown | TestSessionStatus::Running
        ) {
            let sid = rec.session_id.clone();
            rec.status = TestSessionStatus::Cancelled;
            rec.message = Some(reason.to_string());
            drop(inner);
            self.bump_revision();
            Some(sid)
        } else {
            None
        }
    }

    pub fn mark_shutdown(&self) {
        let mut inner = lock_or_recover(&self.inner);
        inner.shutdown = true;
        if let Some(r) = inner.current.as_mut() {
            if matches!(
                r.status,
                TestSessionStatus::CountingDown | TestSessionStatus::Running
            ) {
                r.status = TestSessionStatus::Cancelled;
                r.message = Some("应用退出，真实测试已终止".to_string());
            }
        }
        drop(inner);
        self.bump_revision();
    }
}

/// 只有引擎明确回报 `RunOutcome::Completed` 才把真实测试标为 Completed；其余按语义区分取消与失败。
pub fn live_test_status_from_outcome(outcome: RunOutcome) -> (TestSessionStatus, Option<String>) {
    match outcome {
        RunOutcome::Completed => (TestSessionStatus::Completed, None),
        RunOutcome::CancelledByRelease => (
            TestSessionStatus::Cancelled,
            Some("触发按键已松开，真实测试提前结束".to_string()),
        ),
        RunOutcome::CancelledByProfileSwitch => (
            TestSessionStatus::Cancelled,
            Some("切换方案取消了正在运行的真实测试".to_string()),
        ),
        RunOutcome::StoppedByUser => (
            TestSessionStatus::Cancelled,
            Some("用户主动停止了真实测试".to_string()),
        ),
        RunOutcome::MasterDisabled => (
            TestSessionStatus::Cancelled,
            Some("总开关关闭取消了真实测试".to_string()),
        ),
        RunOutcome::EmergencyStopped => (
            TestSessionStatus::Cancelled,
            Some("急停取消了真实测试".to_string()),
        ),
        RunOutcome::InputSendFailed => (
            TestSessionStatus::Failed,
            Some("发送模拟输入失败，真实测试终止".to_string()),
        ),
        RunOutcome::RateLimitTripped => (
            TestSessionStatus::Failed,
            Some("触发输入速率限制熔断，真实测试终止".to_string()),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_outcome_maps_only_completed_to_completed() {
        assert_eq!(
            live_test_status_from_outcome(RunOutcome::Completed),
            (TestSessionStatus::Completed, None)
        );
        for outcome in [
            RunOutcome::CancelledByRelease,
            RunOutcome::CancelledByProfileSwitch,
            RunOutcome::StoppedByUser,
            RunOutcome::MasterDisabled,
            RunOutcome::EmergencyStopped,
        ] {
            let (status, msg) = live_test_status_from_outcome(outcome);
            assert_eq!(
                status,
                TestSessionStatus::Cancelled,
                "{outcome:?} 应为 Cancelled"
            );
            assert!(msg.is_some());
        }
        for outcome in [RunOutcome::InputSendFailed, RunOutcome::RateLimitTripped] {
            let (status, msg) = live_test_status_from_outcome(outcome);
            assert_eq!(status, TestSessionStatus::Failed, "{outcome:?} 应为 Failed");
            assert!(msg.is_some());
        }
    }
}
