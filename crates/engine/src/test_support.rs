//! 引擎测试公共模块（阶段 0 冻结提供）：`MockClock` 与 `MockInputSink`。
//!
//! 两者均可在测试中跨引用共享（内部使用轻量 `Arc<Mutex<...>>` 测试状态，`MockClock` 使用原子计数），
//! 引擎构造时传入 `Arc<MockClock>`（作为 `Arc<dyn Clock>`）与 `MockInputSink::clone()` 作为 `InputSink`，
//! 测试代码即可通过另一份句柄推进虚拟时间、注入后端故障与断言动作时间线/无残留按键。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use core_types::{BackendCapabilities, BackendError, Clock, InputAction, InputSink, SendMeta};

/// 可手动推进的虚拟单调时钟（微秒）。
#[derive(Debug, Clone, Default)]
pub struct MockClock {
    micros: Arc<AtomicU64>,
}

impl MockClock {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_millis(start_ms: u64) -> Self {
        Self {
            micros: Arc::new(AtomicU64::new(start_ms.saturating_mul(1_000))),
        }
    }

    pub fn advance_micros(&self, delta_micros: u64) -> u64 {
        self.micros.fetch_add(delta_micros, Ordering::SeqCst) + delta_micros
    }

    pub fn advance_ms(&self, delta_ms: u64) -> u64 {
        self.advance_micros(delta_ms.saturating_mul(1_000))
    }

    pub fn set_micros(&self, micros: u64) {
        self.micros.store(micros, Ordering::SeqCst);
    }

    pub fn set_ms(&self, ms: u64) {
        self.set_micros(ms.saturating_mul(1_000));
    }

    pub fn now_ms(&self) -> u64 {
        self.micros.load(Ordering::SeqCst) / 1_000
    }

    pub fn as_clock_arc(&self) -> Arc<dyn Clock> {
        Arc::new(self.clone())
    }
}

impl Clock for MockClock {
    fn now_micros(&self) -> u64 {
        self.micros.load(Ordering::SeqCst)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SentBatch {
    pub actions: Vec<InputAction>,
    pub meta: SendMeta,
}

#[derive(Debug, Default)]
struct MockSinkState {
    batches: Vec<SentBatch>,
    all_actions: Vec<InputAction>,
    fail_queue: Vec<BackendError>,
    batch_counter: u64,
}

/// 记录所有发送动作的内存 `InputSink`，支持按计划注入 `SendInput` 失败。
#[derive(Debug, Clone, Default)]
pub struct MockInputSink {
    inner: Arc<Mutex<MockSinkState>>,
}

impl MockInputSink {
    pub fn new() -> Self {
        Self::default()
    }

    /// 下一次 `send_batch` 返回错误（不记录动作）。
    pub fn fail_next(&self, err: BackendError) {
        let mut st = self.lock_state();
        st.fail_queue.push(err);
    }

    pub fn batch_count(&self) -> usize {
        self.lock_state().batches.len()
    }

    pub fn all_actions(&self) -> Vec<InputAction> {
        self.lock_state().all_actions.clone()
    }

    pub fn all_batches(&self) -> Vec<SentBatch> {
        self.lock_state().batches.clone()
    }

    /// 取自上次调用本方法以来新收到的全部动作，并清空增量（供 Fixture `actionsSinceLastAssert` 使用）。
    pub fn take_new_actions_since(&self, cursor: &mut usize) -> Vec<InputAction> {
        let st = self.lock_state();
        let start = (*cursor).min(st.all_actions.len());
        let out = st.all_actions[start..].to_vec();
        *cursor = st.all_actions.len();
        out
    }

    pub fn clear_recorded(&self) {
        let mut st = self.lock_state();
        st.batches.clear();
        st.all_actions.clear();
    }

    /// 基于已记录动作历史推算当前仍处于“按下未松开”的键/鼠标键描述列表。
    /// `TypeChar`（UNICODE 注入）由后端成对发送 down/up，不算持续按住。
    pub fn currently_held_inputs(&self) -> Vec<String> {
        let actions = self.all_actions();
        compute_held_from_actions(&actions)
    }

    pub fn assert_no_stuck_inputs(&self) {
        let held = self.currently_held_inputs();
        assert!(held.is_empty(), "检测到残留未松开的输入：{held:?}");
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, MockSinkState> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl InputSink for MockInputSink {
    fn send_batch(&mut self, actions: &[InputAction], meta: SendMeta) -> Result<(), BackendError> {
        let mut st = self.lock_state();
        if !st.fail_queue.is_empty() {
            return Err(st.fail_queue.remove(0));
        }
        st.batch_counter = st.batch_counter.saturating_add(1);
        st.batches.push(SentBatch {
            actions: actions.to_vec(),
            meta,
        });
        st.all_actions.extend_from_slice(actions);
        Ok(())
    }

    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities::default()
    }
}

/// 纯函数：按集合语义计算动作序列结束后仍按住的键盘/鼠标输入（同键重复 KeyDown 去重）。
pub fn compute_held_from_actions(actions: &[InputAction]) -> Vec<String> {
    let mut held_keys: Vec<String> = Vec::new();
    let mut held_buttons: Vec<core_types::MacroMouseButton> = Vec::new();

    for action in actions {
        match action {
            InputAction::KeyDown { key } => {
                let label = core_types::display_key(key);
                if !held_keys.contains(&label) {
                    held_keys.push(label);
                }
            }
            InputAction::KeyUp { key } => {
                let label = core_types::display_key(key);
                held_keys.retain(|k| k != &label);
            }
            InputAction::MouseDown { button } => {
                if !held_buttons.contains(button) {
                    held_buttons.push(*button);
                }
            }
            InputAction::MouseUp { button } => {
                held_buttons.retain(|b| b != button);
            }
            _ => {}
        }
    }

    let mut out = Vec::new();
    for k in held_keys {
        out.push(format!("key:{k}"));
    }
    for b in held_buttons {
        out.push(format!("mouse:{}", b.as_str()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_types::{KeyRef, MacroMouseButton};

    #[test]
    fn mock_clock_advances_and_shares_across_handles() {
        let clock = MockClock::from_millis(100);
        let dyn_clock: Arc<dyn Clock> = clock.as_clock_arc();
        assert_eq!(dyn_clock.now_micros(), 100_000);
        clock.advance_ms(50);
        assert_eq!(dyn_clock.now_micros(), 150_000);
    }

    #[test]
    fn mock_sink_records_batches_and_tracks_held_and_failures() {
        let mut sink = MockInputSink::new();
        let inspect = sink.clone();
        sink.send_batch(
            &[
                InputAction::KeyDown {
                    key: KeyRef::named("LCTRL"),
                },
                InputAction::KeyDown {
                    key: KeyRef::named("LCTRL"),
                },
                InputAction::MouseDown {
                    button: MacroMouseButton::Left,
                },
            ],
            SendMeta::default(),
        )
        .unwrap();
        assert_eq!(inspect.currently_held_inputs().len(), 2); // 去重

        sink.fail_next(BackendError::send_partial(1, 0, 0, "UIPI blocked"));
        assert!(sink
            .send_batch(
                &[InputAction::KeyUp {
                    key: KeyRef::named("LCTRL")
                }],
                SendMeta::default()
            )
            .is_err());
        assert_eq!(inspect.currently_held_inputs().len(), 2); // 失败批次未生效

        sink.send_batch(
            &[
                InputAction::KeyUp {
                    key: KeyRef::named("LCTRL"),
                },
                InputAction::MouseUp {
                    button: MacroMouseButton::Left,
                },
            ],
            SendMeta::default(),
        )
        .unwrap();
        inspect.assert_no_stuck_inputs();

        let mut cursor = 0;
        let first = inspect.take_new_actions_since(&mut cursor);
        assert_eq!(first.len(), 5); // 第一批 3 个 + 最后一批 2 个（失败批次未记录）
        assert!(inspect.take_new_actions_since(&mut cursor).is_empty());
    }
}
