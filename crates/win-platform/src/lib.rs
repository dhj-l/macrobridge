//! Windows 平台层封装（阶段 1 由 Agent D 实现钩子、SendInput、定时器、热键与权限封装）。
//!
//! unsafe 约束（PRD 0.1）：本 crate 根级默认 `deny(unsafe_code)`；阶段 1 仅允许在极窄的 Win32 封装子模块
//! （例如 `src/win32/` 内模块顶部显式 `#![allow(unsafe_code)]`）使用 `unsafe`，且每一处 `unsafe` 块必须紧邻
//! `// SAFETY:` 中文说明。其余所有模块保持无 unsafe。
//!
//! 阶段 0 已提供：`coord`（PRD 9.8 公式）、`routing`（ArcSwap 路由快照容器）、`channels`（队列容量与通道构造）、
//! `win32_info`（`INPUT` 结构体大小检查）与 `EXTRA_INFO_MAGIC` 魔数常量。

#![deny(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

pub mod channels;
pub mod clock;
pub mod coord;
pub mod dpi;
pub mod foreground;
pub mod hook;
pub mod hotkey;
pub mod launcher;
pub mod overlay_toast;
pub mod permissions;
pub mod routing;
pub mod send_input_backend;
pub mod single_instance;
pub mod startup;
pub mod suppression;
pub mod timer;
pub mod win32_info;

mod win32;
mod win_str;

pub const EXTRA_INFO_MAGIC: u64 = core_types::SELF_INJECT_EXTRA_INFO_MAGIC;
pub const WHEEL_DELTA: i32 = 120;

/// 当前进程内存快照（供性能基准与诊断输出使用；采集失败返回 `None`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessMemorySnapshot {
    pub working_set_bytes: u64,
    /// 提交内存（PagefileUsage / PrivateUsage 口径）。
    pub private_bytes: u64,
}

/// 读取当前进程工作集与提交内存。
pub fn process_memory_snapshot() -> Option<ProcessMemorySnapshot> {
    win32::sysinfo::current_process_memory().map(|(working_set_bytes, private_bytes)| {
        ProcessMemorySnapshot {
            working_set_bytes,
            private_bytes,
        }
    })
}
