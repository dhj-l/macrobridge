//! 钩子线程 -> 引擎/宿主的跨线程队列容量与通道构造（PRD 6.3）。
//!
//! 队列满时的保护策略：物理 Release 事件（KeyUp / MouseUp）必须保留专用容量。
//! 本模块提供双通道结构：普通事件有界队列 + Release 专用有界队列（容量独立），保证普通洪峰不会挤占 Release 槽位。

use core_types::HookEvent;
use crossbeam_channel::{Receiver, Sender};

/// 普通物理/注入离散事件队列默认容量（PRD 6.3：默认 4096 事件）。
pub const HOOK_NORMAL_QUEUE_CAPACITY: usize = 4_096;
/// 物理 Release 专用保留队列容量（独立槽位，绝不因普通队列满而丢 Release）。
pub const HOOK_RELEASE_QUEUE_CAPACITY: usize = 2_048;
/// 控制热键高优先级通道容量（WM_HOTKEY 等控制事件）。
pub const CONTROL_CHANNEL_CAPACITY: usize = 256;

pub struct HookEventQueues {
    pub normal_tx: Sender<HookEvent>,
    pub normal_rx: Receiver<HookEvent>,
    pub release_tx: Sender<HookEvent>,
    pub release_rx: Receiver<HookEvent>,
}

/// 创建一套物理事件队列：普通事件与 Release 事件分流（PRD 6.3 Release 保护）。
pub fn create_hook_event_queues() -> HookEventQueues {
    let (normal_tx, normal_rx) = crossbeam_channel::bounded(HOOK_NORMAL_QUEUE_CAPACITY);
    let (release_tx, release_rx) = crossbeam_channel::bounded(HOOK_RELEASE_QUEUE_CAPACITY);
    HookEventQueues {
        normal_tx,
        normal_rx,
        release_tx,
        release_rx,
    }
}

/// 判断是否属于 Release 事件（应进入 Release 保留队列，保证洪峰下不被丢弃）。
pub fn is_release_event(event: &HookEvent) -> bool {
    event.is_release()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_types::PhysicalMouseButton;

    #[test]
    fn release_channel_is_independent_of_normal_queue() {
        let q = create_hook_event_queues();
        // 塞满普通队列至超容量测试（此处直接塞入 HOOK_NORMAL_QUEUE_CAPACITY 个非 Release 事件）
        for _ in 0..HOOK_NORMAL_QUEUE_CAPACITY {
            let ev = HookEvent::mouse_button(PhysicalMouseButton::X1, true, false, false, 0);
            assert!(!is_release_event(&ev));
            assert!(q.normal_tx.try_send(ev).is_ok());
        }
        // 普通队列满，Release 队列依然可以投递并取出
        let rel = HookEvent::mouse_button(PhysicalMouseButton::X1, false, false, false, 1);
        assert!(is_release_event(&rel));
        assert!(q.release_tx.try_send(rel).is_ok());
        assert_eq!(q.release_rx.try_recv().ok(), Some(rel));
        assert!(q.release_rx.try_recv().is_err());
    }
}
