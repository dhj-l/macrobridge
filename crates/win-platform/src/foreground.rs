//! 前台窗口进程探测（阶段 1 V1.1-2）：`GetForegroundWindow` + `GetWindowThreadProcessId` +
//! `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` + `QueryFullProcessImageNameW`。
//!
//! unsafe 仅隔离在 `win32/foreground.rs`；本模块无 unsafe，失败/桌面/无权限/系统进程返回 `None` 且绝不 panic。

use core_types::ForegroundAppInfo;

/// 从完整 exe 路径取进程名（同时兼容 `\` 与 `/` 分隔符；空输入返回空串）。
pub fn process_name_from_path(path: &str) -> String {
    path.rsplit(['\\', '/'])
        .next()
        .unwrap_or(path)
        .trim()
        .to_string()
}

/// 当前前台窗口是否属于本进程（主窗口正在前台，而不是被全屏游戏/其他程序抢占）。
pub fn is_foreground_window_owned_by_current_process() -> bool {
    crate::win32::foreground::foreground_window_belongs_to_current_process()
}

/// 探测当前前台窗口所属进程信息；任何失败返回 `None`。
pub fn foreground_app_info() -> Option<ForegroundAppInfo> {
    let exe_path = crate::win32::foreground::foreground_process_path()?;
    let process_name = process_name_from_path(&exe_path);
    if process_name.is_empty() {
        return None;
    }
    Some(ForegroundAppInfo {
        process_name,
        exe_path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_name_from_path_handles_windows_and_forward_slashes() {
        assert_eq!(
            process_name_from_path(r"C:\Program Files\Game\yuanshen.exe"),
            "yuanshen.exe"
        );
        assert_eq!(process_name_from_path("/usr/bin/chrome"), "chrome");
        assert_eq!(process_name_from_path("notepad.exe"), "notepad.exe");
        assert_eq!(process_name_from_path("   "), "");
    }

    #[test]
    fn foreground_probe_returns_option_without_panicking() {
        // 只读探测当前桌面前台窗口，不修改系统状态；任何环境都应安全返回 Some/None。
        let info = foreground_app_info();
        if let Some(info) = info {
            assert!(!info.process_name.is_empty());
            assert!(!info.exe_path.is_empty());
        }
    }
}
