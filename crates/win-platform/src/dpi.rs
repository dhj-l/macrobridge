//! DPI Awareness 初始化与虚拟桌面边界查询（PRD 9.8）。

use core_types::ApiError;

use crate::win32;

pub use crate::permissions::{
    codepage_to_encoding, is_elevated, map_shell_execute_error, restart_process_as_admin,
    system_ansi_encoding,
};

/// Win32 `ERROR_ACCESS_DENIED`（5）及其 HRESULT 形式 `0x80070005`。
pub fn is_dpi_already_set_code(code: u32) -> bool {
    code == 5 || code == 0x8007_0005
}

/// 初始化进程 DPI Awareness 为 Per-Monitor V2（PRD 9.8）。
///
/// 若 Tauri/manifest 已提前设置过 DPI Awareness，`SetProcessDpiAwarenessContext` 会返回 `E_ACCESSDENIED`/`ERROR_ACCESS_DENIED`，
/// 本函数将这种情况视为幂等成功返回 `Ok(())`。
pub fn init_dpi_awareness_per_monitor_v2() -> Result<(), ApiError> {
    match win32::sysinfo::set_dpi_per_monitor_v2() {
        Ok(()) => Ok(()),
        Err(code) if is_dpi_already_set_code(code) => Ok(()),
        Err(code) => Err(ApiError::new(
            "DPI_INIT_FAILED",
            format!("初始化 Per-Monitor V2 DPI Awareness 失败，系统错误码：{code}（0x{code:08X}）"),
        )),
    }
}

/// 返回当前虚拟桌面矩形 `(left, top, width, height)`，其中宽高保证至少为 1。
pub fn virtual_screen_rect() -> (i32, i32, i32, i32) {
    let (left, top, width, height) = win32::sysinfo::virtual_screen_metrics();
    (left, top, width.max(1), height.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_screen_dimensions_are_positive() {
        let (left, top, width, height) = virtual_screen_rect();
        assert!(width >= 1, "虚拟桌面宽度必须为正：left={left}, top={top}");
        assert!(height >= 1, "虚拟桌面高度必须为正：left={left}, top={top}");
        assert!(width < 1_000_000 && height < 1_000_000);
    }

    #[test]
    fn dpi_already_set_code_recognizes_access_denied_forms() {
        assert!(is_dpi_already_set_code(5));
        assert!(is_dpi_already_set_code(0x8007_0005));
        assert!(!is_dpi_already_set_code(0));
        assert!(!is_dpi_already_set_code(1409));
    }

    #[test]
    fn init_dpi_awareness_is_idempotent_in_process() {
        assert!(init_dpi_awareness_per_monitor_v2().is_ok());
        assert!(init_dpi_awareness_per_monitor_v2().is_ok());
    }
}
