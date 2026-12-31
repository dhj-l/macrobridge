//! 极窄 Win32 unsafe 封装层：crate 内唯一允许 `unsafe` 的位置（所有文件首行 `#![allow(unsafe_code)]`）。

pub(crate) mod clock;
pub(crate) mod foreground;
pub(crate) mod hooks;
pub(crate) mod hotkey;
pub(crate) mod launcher;
pub(crate) mod msg;
pub(crate) mod overlay_toast;
pub(crate) mod registry;
pub(crate) mod send;
pub(crate) mod sysinfo;
pub(crate) mod timer;
