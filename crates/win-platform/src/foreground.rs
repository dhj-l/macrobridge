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

/// 纯判定：系统前台窗口（主窗口自身或其 WebView 子窗口）是否属于主窗口窗口树。
/// 不读取顶层 HWND 的焦点字段，因此顶层窗口收到 `WM_KILLFOCUS` 但系统前台仍是本窗口树时为 true。
pub fn is_main_window_tree_foreground(
    main_root_hwnd: isize,
    foreground_hwnd: Option<isize>,
    foreground_root_hwnd: Option<isize>,
    foreground_pid: Option<u32>,
    current_pid: u32,
    main_visible: bool,
    main_minimized: bool,
) -> bool {
    if main_root_hwnd == 0 || !main_visible || main_minimized {
        return false;
    }
    let (Some(fg_hwnd), Some(fg_root), Some(pid)) =
        (foreground_hwnd, foreground_root_hwnd, foreground_pid)
    else {
        return false;
    };
    fg_hwnd != 0 && fg_root == main_root_hwnd && pid != 0 && pid == current_pid
}

/// 系统级主窗口前台检查：`is_visible && !is_minimized` 且 `GetForegroundWindow` 属于当前进程、
/// 其 `GetAncestor(GA_ROOT)` 等于主窗口根句柄（排除同进程 toast/浮层窗口冒充主窗口）。
pub fn main_window_is_system_foreground(
    main_hwnd: isize,
    main_visible: bool,
    main_minimized: bool,
) -> bool {
    crate::win32::foreground::main_window_is_system_foreground(
        main_hwnd,
        main_visible,
        main_minimized,
    )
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

    #[test]
    fn wm_killfocus_on_top_level_still_counts_foreground_when_root_matches() {
        const MAIN_HWND: isize = 0x1000;
        const WEBVIEW_CHILD_HWND: isize = 0x2000;
        const CURRENT_PID: u32 = 4242;

        // 模拟顶层 HWND 收到 WM_KILLFOCUS（is_focused=false），但 GetForegroundWindow 仍是主窗口自身。
        assert!(is_main_window_tree_foreground(
            MAIN_HWND,
            Some(MAIN_HWND),
            Some(MAIN_HWND),
            Some(CURRENT_PID),
            CURRENT_PID,
            true,
            false,
        ));
        // GetForegroundWindow 指向 WebView2 子窗口：同 PID、GA_ROOT 等于主窗口根句柄，同样算前台。
        assert!(is_main_window_tree_foreground(
            MAIN_HWND,
            Some(WEBVIEW_CHILD_HWND),
            Some(MAIN_HWND),
            Some(CURRENT_PID),
            CURRENT_PID,
            true,
            false,
        ));
        // 模拟同进程 toast/浮层 HWND 抢前台：根句柄不是主窗口，不能冒充主窗口焦点。
        const TOAST_HWND: isize = 0x3000;
        assert!(!is_main_window_tree_foreground(
            MAIN_HWND,
            Some(TOAST_HWND),
            Some(TOAST_HWND),
            Some(CURRENT_PID),
            CURRENT_PID,
            true,
            false,
        ));
        // 切到其他进程窗口：PID 不同，判为非前台。
        assert!(!is_main_window_tree_foreground(
            MAIN_HWND,
            Some(0x9000),
            Some(0x9000),
            Some(CURRENT_PID + 1),
            CURRENT_PID,
            true,
            false,
        ));
        // 隐藏或最小化即使句柄条件满足也判 false。
        assert!(!is_main_window_tree_foreground(
            MAIN_HWND,
            Some(MAIN_HWND),
            Some(MAIN_HWND),
            Some(CURRENT_PID),
            CURRENT_PID,
            false,
            false,
        ));
        assert!(!is_main_window_tree_foreground(
            MAIN_HWND,
            Some(MAIN_HWND),
            Some(MAIN_HWND),
            Some(CURRENT_PID),
            CURRENT_PID,
            true,
            true,
        ));
        // GetForegroundWindow 为空（None/0）一律 false。
        assert!(!is_main_window_tree_foreground(
            MAIN_HWND,
            None,
            None,
            None,
            CURRENT_PID,
            true,
            false,
        ));
    }
}
